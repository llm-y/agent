#!/usr/bin/env python3
"""Chrome bermerek + ekstensi dari Chrome Web Store + llmy dari installer publik, seperti pengguna (CI, uji-chrome-toko.yml).
Laporan pengguna 2026-12-28/31: "Error when communicating with the native messaging host". Butuh websocket-client.
python uji-chrome-toko.py <chrome> <versi llmy lama> [llmy build ini]: build ini menggantikan "llmy update" dari rilis publik (dibuat dengan
LLMY_VERSION di bawah rilis publik, agar pembaruannya sendiri ikut diuji). LLMY_UJI_PS1: alamat install.ps1 sebelum tayang."""
import json, os, shutil, subprocess, sys, time, urllib.request
from pathlib import Path

import websocket

chrome, lama, build = sys.argv[1], sys.argv[2].lstrip("v"), (sys.argv[3] if len(sys.argv) > 3 and sys.argv[3] else None)
WIN = sys.platform == "win32"
W = Path(os.environ["RUNNER_TEMP"]).resolve() / "uji-toko"
shutil.rmtree(W, ignore_errors=True)
W.mkdir(parents=True)
ID = "kpamhfnakgbaojabbocmpfamdlmfohon"
EXE = Path(os.environ["LOCALAPPDATA"]) / "Programs/llmy/llmy.exe" if WIN else Path.home() / ".local/bin/llmy"
STATE = Path(os.environ["LOCALAPPDATA"]) / "llmy" if WIN else Path.home() / ".local/state/llmy"
BAWAAN = {"darwin": "Library/Application Support/Google/Chrome", "linux": ".config/google-chrome"}.get(sys.platform)
gagal = 0


def cek(nama, ok, info=""):
    global gagal
    gagal += not ok
    print(("LULUS " if ok else "GAGAL ") + nama + ("" if ok else f"\n   {str(info)[:1500]}"), flush=True)
    return ok


def lari(cmd, env=None, batas=300):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=batas,
                       stdin=subprocess.DEVNULL, env={**os.environ, **(env or {})})
    print("$", *[str(c)[:120] for c in cmd], f"-> {r.returncode}\n" + (r.stdout + r.stderr).strip()[-1800:], flush=True)
    return r


def pasang(versi=None):
    e = {"LLMY_GIT": "no", "LLMY_SEARXNG": "no", **({"LLMY_VERSION": versi} if versi else {})}
    if WIN:
        return lari(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "irm " + (os.environ.get("LLMY_UJI_PS1") or "https://ll.my.id/install.ps1") + " | iex"], e)
    return lari(["sh", "-c", "curl -fsSL https://ll.my.id/install.sh | sh"], e)


def perbarui():
    """`llmy update` seperti pengguna. Untuk build yang belum rilis: tukar berkas seperti update.rs."""
    if not build:
        return lari([EXE, "update"])
    suf = ".exe" if WIN else ""
    tua = EXE.with_name(f".llmy.lama{suf}")
    tua.unlink(missing_ok=True)
    EXE.rename(tua)
    shutil.copy(build, EXE)
    return lari([EXE, "--version"])


class Browser:
    def __init__(self, nama, port):
        self.port, self.profil = port, W / nama
        self.profil.mkdir()
        self.log = open(W / f"{nama}.log", "wb")
        self.p = None

    def buka(self):
        if BAWAAN:  # dengan --user-data-dir, manifest per pengguna dibaca dari folder itu
            shutil.copytree(Path.home() / BAWAAN / "NativeMessagingHosts", self.profil / "NativeMessagingHosts", dirs_exist_ok=True)
        self.p = subprocess.Popen([chrome, "--headless=new", f"--user-data-dir={self.profil}", "--no-first-run", "--no-default-browser-check",
                                   "--enable-logging=stderr", f"--remote-debugging-port={self.port}", "--remote-allow-origins=*",
                                   *(["--no-sandbox"] if sys.platform == "linux" else []), "about:blank"], stdout=self.log, stderr=self.log)
        for _ in range(60):
            try:
                print("browser:", self.http("version")["Browser"], flush=True)
                return
            except OSError:
                time.sleep(1)

    def http(self, jalur, method="GET"):
        return json.load(urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{self.port}/json/{jalur}", method=method), timeout=10))

    def popup(self, detik, sampai=None, tekan=False):
        """Buka popup ekstensi, baca statusnya sampai `sampai` muncul atau waktu habis -> daftar status yang terlihat."""
        lihat, akhir, sudah = [], time.time() + detik, False
        while time.time() < akhir:
            t = None
            try:
                t = self.http(f"new?chrome-extension://{ID}/popup.html", "PUT")
                ws = websocket.create_connection(t["webSocketDebuggerUrl"], timeout=20)
                for i in range(1, 1000):
                    time.sleep(0.5)
                    js = "(document.getElementById('status')?.textContent||'belum terpasang')+' | '+(document.getElementById('galat')?.textContent||'')"
                    if tekan and not sudah and i > 2:
                        js, sudah = "document.getElementById('sambung').click(),'tekan Sambung ulang'", True
                    ws.send(json.dumps(dict(id=i, method="Runtime.evaluate", params=dict(expression=js))))
                    while (b := json.loads(ws.recv())).get("id") != i:
                        pass
                    s = b["result"]["result"].get("value")
                    if s not in lihat:
                        lihat.append(s)
                    if s and s.startswith("belum terpasang"):
                        break
                    if (sampai and s and sampai in s) or time.time() > akhir:
                        return lihat
            except (OSError, websocket.WebSocketException, KeyError) as e:
                g = f"({type(e).__name__}: {str(e)[:200]})"
                if g not in lihat:
                    lihat.append(g)
            finally:
                if t:
                    try:
                        urllib.request.urlopen(f"http://127.0.0.1:{self.port}/json/close/{t['id']}", timeout=5).read()
                    except OSError:
                        pass
            time.sleep(2)
        return lihat

    def tutup(self):
        self.p.terminate()
        self.p.wait(20)
        time.sleep(2)
        if WIN:
            lari(["taskkill", "/F", "/T", "/PID", self.p.pid])


def terpasang(b):
    lihat = b.popup(120, sampai="llmy")
    return cek("ekstensi dari Chrome Web Store terpasang di Chrome", any("llmy" in (s or "") for s in lihat), lihat)


if BAWAAN:
    (Path.home() / BAWAAN).mkdir(parents=True, exist_ok=True)

print(f"\n== 1. llmy {lama} (keadaan pengguna) ==", flush=True)
pasang(lama)
lari([EXE, "chrome", "install", "--no-download"])
b = Browser("satu", 9341)
b.buka()
try:
    if not terpasang(b):
        sys.exit(1)
    lihat = b.popup(12, sampai="Tersambung")
    print("INFO  versi lama:", lihat, flush=True)
    if WIN:
        cek("galat pengguna terulang di versi lama", any("Error when communicating" in (s or "") for s in lihat), lihat)

    print("\n== 2. llmy update, browser tetap terbuka, tekan Sambung ulang ==", flush=True)
    r = perbarui()
    cek("pembaruan berhasil", r.returncode == 0, r.stdout + r.stderr)
    lihat = b.popup(20, sampai="Tersambung ke", tekan=True)
    cek("tersambung sesudah llmy update saja", any((s or "").startswith("Tersambung") for s in lihat), lihat)
    r = lari([EXE, "chrome", "status"])
    cek("llmy chrome status: tersambung", "ekstensi: tersambung" in r.stdout, r.stdout)

    print("\n== 3. memperbarui selagi browser memakai llmy ==", flush=True)
    host = lambda: json.loads((STATE / "chrome/host.json").read_text())["pid"]  # noqa: E731
    if build:  # browser menjalankan berkas yang menjadi .llmy.lama pada pembaruan pertama; pembaruan kedua harus menyingkirkannya
        pid = host()
        for putaran in (1, 2):
            r = lari([EXE, "update"])
            v = lari([EXE, "--version"]).stdout
            cek(f"llmy update selagi browser memakai llmy ({putaran})", r.returncode == 0 and "0.0.1" not in v, r.stdout + r.stderr + v)
            EXE.rename(EXE.with_name("geser" + EXE.suffix)) if putaran == 1 else None
            shutil.copy(build, EXE) if putaran == 1 else None
        cek("host yang dipakai browser tidak terputus", host() == pid, (pid, host()))
        print("isi folder:", sorted(p.name for p in EXE.parent.iterdir()), flush=True)
        os.kill(pid, 15)  # host buatan uji ini: ekstensi lalu menjalankan llmy.exe yang baru
        cek("ekstensi menyambung lagi ke llmy yang baru", any((s or "").startswith("Tersambung") for s in b.popup(30, sampai="Tersambung ke", tekan=True)))
    r = pasang(lama)
    v = lari([EXE, "--version"]).stdout
    cek("installer menimpa llmy yang sedang dipakai browser", r.returncode == 0 and lama in v, r.stdout + r.stderr + v)
finally:
    b.tutup()

print("\n== 4. folder pengguna berspasi, beraksen, dan ber-& ==", flush=True)
rumah = W / "Siti Nurbaya é & (co)"
exe2 = rumah / "Programs/llmy" / EXE.name
exe2.parent.mkdir(parents=True)
if build:
    shutil.copy(build, exe2)
else:
    pasang()
    shutil.copy(EXE, exe2)
env = {"LOCALAPPDATA": str(rumah)} if WIN else {}
r = lari([exe2, "chrome", "install", "--no-download"], env)
cek("host di folder itu jalan", "✓ host" in r.stdout, r.stdout)
b = Browser("dua", 9342)
b.buka()
try:
    terpasang(b)
    lihat = b.popup(20, sampai="Tersambung ke", tekan=True)
    cek("tersambung dari folder itu", any((s or "").startswith("Tersambung") for s in lihat), lihat)
finally:
    b.tutup()

print("\n== 5. ekstensi dipasang lebih dulu, llmy didaftarkan 3 menit kemudian ==", flush=True)
exe3, env = EXE, {}  # folder data yang sama dengan yang diwarisi browser
if build:
    EXE.unlink()
    shutil.copy(build, EXE)
else:
    pasang()
lari([exe3, "chrome", "remove"])
b = Browser("tiga", 9343)
if BAWAAN:
    (Path.home() / BAWAAN / "NativeMessagingHosts").mkdir(parents=True, exist_ok=True)
b.buka()
try:
    terpasang(b)
    time.sleep(180)
    lari([exe3, "chrome", "install", "--no-download"], env)
    if BAWAAN:
        shutil.copytree(Path.home() / BAWAAN / "NativeMessagingHosts", b.profil / "NativeMessagingHosts", dirs_exist_ok=True)
    b.http("new?https://ll.my.id/", "PUT")  # pengguna membuka tab: ekstensi yang sudah tidur bangun
    for i in range(8):
        time.sleep(10)
        r = lari([exe3, "chrome", "status"], env)
        if ok := "ekstensi: tersambung" in r.stdout:
            break
    cek("ekstensi menyambung sendiri saat pengguna membuka tab", ok, r.stdout)
finally:
    b.tutup()
    print("\n".join(l for f in W.glob("*.log") for l in f.read_text(errors="replace").splitlines() if "ative" in l)[-2500:])
sys.exit(1 if gagal else 0)
