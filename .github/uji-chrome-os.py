#!/usr/bin/env python3
"""Ekstensi Chrome + host llmy di Windows, macOS, Linux (CI, uji-chrome-os.yml): python uji-chrome-os.py <llmy> <chrome for testing>
Laporan pengguna 2026-12-28: "Error when communicating with the native messaging host". Butuh websocket-client."""
import glob, json, os, shutil, subprocess, sys, time, urllib.request
from pathlib import Path

import websocket

llmy, chrome = str(Path(sys.argv[1]).resolve()), sys.argv[2]
W = Path(os.environ.get("RUNNER_TEMP", ".")).resolve() / "uji-chrome"
shutil.rmtree(W, ignore_errors=True)
profil = W / "profil"
profil.mkdir(parents=True)
gagal = 0


def cek(nama, ok, info=""):
    global gagal
    gagal += not ok
    print(("LULUS " if ok else "GAGAL ") + nama + ("" if ok else f"\n   {str(info)[:1500]}"), flush=True)


def jalan(*a):
    r = subprocess.run([llmy, *a], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120, stdin=subprocess.DEVNULL)
    print("$ llmy", *a, "\n" + r.stdout + r.stderr, flush=True)
    return r


# Folder profil bawaan harus ada agar llmy tahu browsernya terpasang (macOS, Linux).
bawaan = {"darwin": "Library/Application Support/Google/Chrome", "linux": ".config/google-chrome"}.get(sys.platform)
if bawaan:
    (Path.home() / bawaan).mkdir(parents=True, exist_ok=True)
r = jalan("chrome", "install")
cek("install: host diuji langsung", r.returncode == 0 and "✓ host" in r.stdout, r.stdout + r.stderr)
if bawaan:  # dengan --user-data-dir, manifest per pengguna dibaca dari folder itu
    shutil.copytree(Path.home() / bawaan / "NativeMessagingHosts", profil / "NativeMessagingHosts")
eks = next(l.split(": ", 1)[1] for l in r.stdout.splitlines() if l.startswith("ekstensi v"))
# Pendaftaran salah dari llmy <= v0.76.1 (path berawalan \\\\?\\, laporan pengguna 2026-12-28) dipulihkan sendiri.
if sys.platform == "win32":
    f = Path(os.environ["LOCALAPPDATA"]) / "llmy/chrome/id.ll.llmy.json"
    m = json.loads(f.read_text(encoding="utf-8"))
    cek("manifest: path tanpa awalan \\\\?\\", not m["path"].startswith("\\\\?\\"), m)
    f.write_text(json.dumps({**m, "path": "\\\\?\\" + m["path"]}), encoding="utf-8")
    r2 = jalan("chrome", "status")
    cek("manifest lama dipulihkan", "✓ host" in r2.stdout and json.loads(f.read_text(encoding="utf-8"))["path"] == m["path"], f.read_text(encoding="utf-8"))
ID = "dnekbgilkmbbefgiahafboigkapfjbcg"
log = open(W / "chrome.log", "wb")
p = subprocess.Popen([chrome, "--headless=new", f"--user-data-dir={profil}", f"--load-extension={eks}", "--no-first-run", "--no-default-browser-check", "--enable-logging=stderr",
                      "--remote-debugging-port=9333", "--remote-allow-origins=*", *(["--no-sandbox"] if sys.platform == "linux" else []), "about:blank"], stdout=log, stderr=log)
try:
    for _ in range(60):
        try:
            v = json.load(urllib.request.urlopen("http://127.0.0.1:9333/json/version", timeout=2))
            break
        except OSError:
            time.sleep(0.5)
    t = json.load(urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:9333/json/new?chrome-extension://{ID}/popup.html", method="PUT"), timeout=10))
    ws = websocket.create_connection(t["webSocketDebuggerUrl"], timeout=20)
    lihat = []
    for i in range(24):
        time.sleep(0.5)
        ws.send(json.dumps(dict(id=i, method="Runtime.evaluate", params=dict(expression="document.getElementById('status').textContent+' | '+document.getElementById('galat').textContent"))))
        while (b := json.loads(ws.recv())).get("id") != i:
            pass
        s = b["result"]["result"].get("value")
        if s not in lihat:
            lihat.append(s)
    print(v["Browser"], lihat, flush=True)
    cek("ekstensi tersambung ke host llmy", bool(lihat) and lihat[-1].startswith("Tersambung"), lihat)
    r = jalan("chrome", "status")
    cek("chrome status: tersambung, dan pemeriksaannya tidak memutus host yang dipakai", "tersambung, 0 tab" in r.stdout, r.stdout)
    r = jalan("chrome", "status")
    cek("chrome status kedua kali tetap tersambung", "tersambung, 0 tab" in r.stdout, r.stdout)
finally:
    p.terminate()
    log.close()
    print("\n".join(l for l in (W / "chrome.log").read_text(errors="replace").splitlines() if "ative" in l)[-1500:])
sys.exit(1 if gagal else 0)
