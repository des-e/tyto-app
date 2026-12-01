"""Run a built engine on the fixtures: check-engine.py <engine> <models folder>

GigaAM must give the recorded text on the GPU and on the CPU, Whisper must run and say
something sensible, and the dictionary must be accepted. `ru.wav` is from FLEURS (Google, CC-BY-4.0).
"""

import json
import re
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

ENGINE, MODELS = str(Path(sys.argv[1]).resolve()), Path(sys.argv[2]).resolve()
FIXTURES = Path(__file__).resolve().parents[2] / "server" / "fixtures"
GIGAAM, VAD, TINY = (str(MODELS / f) for f in ("gigaam-v4-e2e-rnnt-f16.gguf", "ggml-silero-v6.2.0.bin", "ggml-tiny.bin"))
RU = json.loads((Path(__file__).parent / "check-engine.json").read_text(encoding="utf-8"))
PORT = 18123
failed = []


def words(text: str) -> list[str]:
    return re.sub(r"[^\w\s]", " ", text.lower().replace("ё", "е")).split()


def check(name: str, ok: bool, detail: str) -> None:
    print(("ok    " if ok else "FAIL  ") + f"{name}: {detail}", flush=True)
    if not ok:
        failed.append(name)


def post(path: str, body: dict) -> None:
    request = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", json.dumps(body).encode(), {"content-type": "application/json"})
    urllib.request.urlopen(request, timeout=300).read()


def transcribe(wav: str, **fields: str) -> str:
    boundary = "tyto-check"
    parts = [f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode() for k, v in fields.items()]
    parts += [f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="a.wav"\r\n\r\n'.encode(),
              (FIXTURES / wav).read_bytes(), f"\r\n--{boundary}--\r\n".encode()]
    request = urllib.request.Request(f"http://127.0.0.1:{PORT}/v1/audio/transcriptions", b"".join(parts),
                                     {"content-type": f"multipart/form-data; boundary={boundary}"})
    return json.load(urllib.request.urlopen(request, timeout=300))["text"].strip()


sys.stdout.reconfigure(encoding="utf-8")
def run(*args: str) -> None:
    started = time.time()
    try:
        done = subprocess.run([ENGINE, *args], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=180)
        check(" ".join(args), done.returncode == 0, f"{time.time() - started:.1f} s: {done.stdout.strip()} {done.stderr.strip()[-1500:]}")
    except subprocess.TimeoutExpired as error:
        check(" ".join(args), False, f"hangs: {error.stdout!r} {error.stderr!r}")


run("--version")
run("devices")
log = open("engine.log", "wb")
server = subprocess.Popen([ENGINE, "serve", "--port", str(PORT)], stdout=log, stderr=log)
try:
    for _ in range(60):
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{PORT}/health", timeout=1)
            break
        except OSError:
            time.sleep(0.5)
    for no_gpu in (False, True):
        where = "CPU" if no_gpu else "GPU if any"
        post("/v1/models/load", {"path": GIGAAM, "no_gpu": no_gpu})
        for wav, expected in RU["gigaam"].items():
            started = time.time()
            text = transcribe(wav, vad_model=VAD)
            check(f"GigaAM, {where}, {wav}", words(text) == words(expected), f"{time.time() - started:.1f} s: {text}")
        first = RU["gigaam"]["ru.wav"].split()[0].strip(",.")
        text = transcribe("ru.wav", vad_model=VAD, replacements=json.dumps([{"word": "Замена", "heard": [first]}]))
        check(f"dictionary, {where}", text.startswith("Замена"), text)
        post("/v1/models/load", {"path": TINY, "no_gpu": no_gpu})
        text = transcribe("single.wav", language="en")
        check(f"Whisper tiny, {where}", RU["whisper"] in words(text), text)
except Exception as error:
    check("engine", False, repr(error))
finally:
    server.kill()
    log.close()
    tail = Path("engine.log").read_bytes().decode("utf-8", "replace")
    print("--- engine log\n" + (tail if failed else tail[-2500:]))
sys.exit(bool(failed))
