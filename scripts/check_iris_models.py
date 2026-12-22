"""Offline parity probe. Never opens an audio device or downloads a model."""
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import time
import wave

import numpy as np
import psutil

repo = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(repo))
root = Path(os.environ["IRIS_MODEL_DIR"])
os.environ["HF_HUB_OFFLINE"] = "1"
out = repo / "artifacts" / "iris-model-parity"
out.mkdir(exist_ok=True, parents=True)


def verify():
    catalog = json.loads((repo / "apps/backend/app/model_manager/catalog.json").read_text("utf8"))
    for entry in catalog:
        if entry["id"] in ("gigaam-v3-rnnt", "teratts-v2"):
            for f in entry["files"]:
                path = root / entry["relative_path"] / f["path"]
                with path.open("rb") as stream:
                    assert hashlib.file_digest(stream, "sha256").hexdigest() == f["sha256"], path
    assert hashlib.sha256((root / "smart-turn/3.2/smart-turn-v3.2-cpu.onnx").read_bytes()).hexdigest() == "2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f"


def cpu(p):
    t = p.cpu_times()
    return t.user + t.system


class Worker:
    def __init__(self, kind):
        self.kind = kind
        start = time.perf_counter()
        args = [os.environ["IRIS_MODEL_WORKER"]]
        self.p = subprocess.Popen([*args, kind, str(root), "4"], stdin=-1, stdout=-1)
        self.proc = psutil.Process(self.p.pid)
        self.call(op="load")
        print(kind, "load ms", round((time.perf_counter()-start)*1000))
        self.start = cpu(self.proc)

    def call(self, data=b"", **meta):
        header = json.dumps(dict(meta, id=1)).encode()
        self.p.stdin.write(struct.pack("<II", len(header), len(data)) + header + data)
        self.p.stdin.flush()
        blocks = []
        while True:
            h, b = struct.unpack("<II", self.p.stdout.read(8))
            r = json.loads(self.p.stdout.read(h))
            assert "error" not in r and r["id"] == 1, r
            blocks.append(self.p.stdout.read(b))
            if len(blocks) == 1:
                self.first = time.perf_counter()
            if not r.get("more"):
                return r, b"".join(blocks)

    def close(self):
        used = cpu(self.proc)
        time.sleep(1)
        print(self.kind, "private MiB", round(self.proc.memory_info().private/2**20, 2),
              "cpu seconds", round(used-self.start, 3), "idle CPU s", cpu(self.proc)-used)
        self.p.stdin.close()
        assert self.p.wait(timeout=10) == 0


def errors(a,b):
    row = list(range(len(b)+1))
    for i, x in enumerate(a,1):
        next_row = [i]
        for j,y in enumerate(b,1):
            next_row.append(min(row[j]+1,next_row[-1]+1,row[j-1]+int(x!=y)))
        row = next_row
    return row[-1]


def speech():
    import re
    manifest = json.loads((repo/"tests/fixtures/live_audio/manifest.json").read_text("utf8"))
    refs = {item["id"]:item["transcript"] for item in manifest["fixtures"]}
    totals = np.zeros(4,dtype=int)
    py = psutil.Process()
    import torch
    from apps.backend.app.conversation.turn import SmartTurnDetector
    from apps.backend.app.voice.gigaam_onnx import GigaAMOnnxSTTProvider, Pcm16Audio
    torch.set_num_threads(1)
    jit = torch.jit.load(str(root / "silero-vad/6.2.1/silero_vad.jit")).eval()
    turn = SmartTurnDetector(root / "smart-turn/3.2/smart-turn-v3.2-cpu.onnx")
    stt = GigaAMOnnxSTTProvider("v3_rnnt", "cpu", next((root / "gigaam-v3-rnnt-onnx").glob("322c*")), cpu_threads=4)
    stt._model = stt._load_model("cpu")
    vad, smart, giga = (Worker(k) for k in ("vad", "turn", "stt"))
    samples = {}
    for path in sorted((repo / "tests/fixtures/live_audio").glob("*.wav")):
        with wave.open(str(path)) as f:
            assert (f.getframerate(), f.getsampwidth(), f.getnchannels()) == (16000, 2, 1)
            samples[path.stem] = f.readframes(f.getnframes())
    samples["long"] = (samples["complete_question_ru"] + bytes(16000)) * 13
    started = cpu(py)
    for name, data in samples.items():
        jit.reset_states()
        x = torch.from_numpy(np.frombuffer(data, "<i2").astype("float32") / 32768)
        with torch.no_grad():
            ref = [jit(v, 16000).item() for v in x.split(512) if v.numel() == 512]
        scores = vad.call(data[:1500], reset=True)[0]["scores"] + vad.call(data[1500:])[0]["scores"]
        delta = np.max(np.abs(np.array(ref) - scores))
        p = turn._predict(data)
        q = smart.call(data)[0]["probability"]
        t = time.perf_counter()
        old = stt._recognize(Pcm16Audio(data))
        u = time.perf_counter()
        new = giga.call(data)[0]["text"]
        v = time.perf_counter()
        print(name, "vad", "%.2g" % delta, "turn", "%.2g" % abs(p-q), "match", old == new,
              "ms py/rs", round((u-t)*1000), round((v-u)*1000), (old,new) if old!=new else "")
        if name in refs and name.endswith("_ru"):
            normalize = lambda s: re.findall(r"[а-яёa-z0-9]+",s.lower().replace("ё","е"))
            ref_words, words = normalize(refs[name]), normalize(new)
            ref_chars, chars = "".join(ref_words), "".join(words)
            totals += [errors(ref_words,words),len(ref_words),errors(ref_chars,chars),len(ref_chars)]
        if name == "long":
            giga.call(data, op="prefix")
            cached = giga.call(data)[0]
            assert cached["reused"] and cached["text"] == new
        assert (p > .5) == (q > .5) and delta < .001 and old == new
    print("errors/words errors/chars",totals,"python combined MiB",round(py.memory_info().private/2**20,2),"cpu seconds",cpu(py)-started)
    for w in (vad, smart, giga):
        w.close()


def embeddings():
    import onnxruntime as ort
    from tokenizers import Tokenizer
    folder = Path(os.environ["IRIS_E5_DIR"])
    tokenizer = Tokenizer.from_file(str(folder/"tokenizer.json"))
    tokenizer.enable_truncation(512)
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = 4
    session = ort.InferenceSession(str(folder/"model.onnx"), opts, providers=["CPUExecutionProvider"])
    w = Worker("e5")
    vectors = []
    for op, text in [("query","Где мой велосипед?"),("passage","Я оставил велосипед у школы."),
                     ("passage","Кошка спит на диване."),("passage","I enjoy music."),("passage","слово "*550)]:
        ids = np.array([tokenizer.encode(op+": "+text).ids], dtype=np.int64)
        values = dict(input_ids=ids, attention_mask=np.ones_like(ids), token_type_ids=np.zeros_like(ids))
        old = session.run(None, {v.name:values[v.name] for v in session.get_inputs()})[0].mean(axis=1)[0]
        old /= np.linalg.norm(old)
        start = time.perf_counter()
        new = np.frombuffer(w.call(op=op,text=text)[1],"<f4")
        print(op,len(ids[0]),"ms",round((time.perf_counter()-start)*1000,1),"max error",np.max(abs(old-new)))
        assert np.allclose(old,new,atol=1e-5)
        vectors.append(new)
    scores = np.stack(vectors[1:]) @ vectors[0]
    print("ranking",scores)
    assert scores.argmax() == 0
    w.close()


def memory():
    import tempfile
    import check_iris_rust_core as base
    with tempfile.TemporaryDirectory() as d:
        profile = Path(d)/"profile"
        base.initialize_profile(profile)
        binary = repo/"apps/iris-core/target/release/iris-core.exe"
        settings = profile / "settings.json"
        config = json.loads(settings.read_text("utf8"))
        config["settings"]["memory_enabled"] = True
        settings.write_text(json.dumps(config),"utf8")
        os.environ["IRIS_EMBEDDING"] = "e5"
        with base.running_core("rust", profile, "http://127.0.0.1:1", binary, semantic=True) as (client, proc, *_):
            def explain():
                result = client.get("/memory/retrieval/explain",params={"q":"велосипед"}).raise_for_status().json()
                print(result["provider"],result["semantic_degraded_reason"])
                return result["provider"]
            assert not psutil.Process(proc.pid).children()
            assert "e5-small" in explain()
            client.put("/internal/game-mode",json={"profile":"all"}).raise_for_status()
            assert "hash" in explain()
            assert not psutil.Process(proc.pid).children()
            client.put("/internal/game-mode",json={"profile":None}).raise_for_status()
            assert "e5-small" in explain()


def lifecycle():
    import tempfile
    import check_iris_rust_core as base
    with tempfile.TemporaryDirectory() as d:
        profile = Path(d)/"profile"
        base.initialize_profile(profile)
        binary = repo/"apps/iris-core/target/release/iris-core.exe"
        with base.running_core("rust", profile, "http://127.0.0.1:1", binary) as (client, proc, *_):
            core = psutil.Process(proc.pid)
            def sample(label):
                children = core.children()
                print(label, "core private MiB",round(core.memory_info().private/2**20,2),
                      "children",[(p.cmdline()[1], round(p.memory_info().private/2**20,2)) for p in children])
                return children
            def api(method, path, **kwargs):
                r = client.request(method,path,timeout=120,**kwargs)
                assert r.is_success, (path,r.status_code,r.text[:200])
                return r.json()
            api("GET","/readiness")
            assert not sample("text")
            t = cpu(core)
            time.sleep(5)
            print("text idle cpu seconds / 5",cpu(core)-t)
            api("PATCH","/settings/runtime",json={"voice_tts_enabled":True})
            for cycle in range(2):
                start = time.perf_counter()
                ready = api("POST","/voice/preparation/start")
                print("cycle",cycle,ready,"ms",round((time.perf_counter()-start)*1000))
                children = sample("loaded")
                assert len(children)==5
                if cycle == 0:
                    victim = next(p for p in children if p.cmdline()[1]=="vad")
                    victim.kill()
                    victim.wait(5)
                    assert api("GET","/readiness")["text_chat"]=="ready"
                    api("POST","/voice/preparation/start")
                    assert len(sample("restarted"))==5
                    api("PUT","/internal/game-mode",json={"profile":"tts"})
                    assert len(sample("tts paused"))==3
                    api("PUT","/internal/game-mode",json={"profile":None})
                children = core.children()
                api("POST","/voice/unload")
                assert not psutil.wait_procs(children,timeout=3)[1]
                assert not sample("unloaded")
            api("PATCH","/settings/runtime",json={"voice_tts_enabled":False})
            api("POST","/voice/preparation/start")
            children = sample("before shutdown")
        assert not psutil.wait_procs(children,timeout=3)[1]
        print("shutdown clean")


if __name__ == "__main__":
    if "memory" in sys.argv:
        memory()
        sys.exit()
    if "lifecycle" in sys.argv:
        lifecycle()
        sys.exit()
    if "e5" in sys.argv:
        embeddings()
        sys.exit()
    verify()
    if "tts" not in sys.argv:
        speech()
    else:
        import io
        from apps.backend.app.voice.providers import apply_wav_delivery
        from apps.backend.app.voice.teratts_provider import TeraTTSProvider
        accent, tts = Worker("accent"), Worker("tts")
        provider = TeraTTSProvider(model_path=next((root/"teratts-v2").glob("f05*")), threads=4, warmup=False)
        provider._model = provider._load_model_sync()
        py = psutil.Process()
        started = cpu(py)
        for i, (text, tempo) in enumerate([
            ("Я открыла замок и вошла в старинный з+амок.", 1.0),
            ("Сегодня 21 декабря. Встреча в 15:30.", 1.0),
            ("На GitHub уже 42 проекта. Всё готово!", 1.1),
        ], 1):
            t = time.perf_counter()
            old, norm, scale = provider._render_sync(text, "ru_f1", "normal", tempo)
            u = time.perf_counter()
            prepared = accent.call(text=text)[0]["model_text"]
            accent_done = time.perf_counter()
            meta, audio = tts.call(model_text=prepared, tempo=tempo, stream=True)
            v = time.perf_counter()
            first_ms = round((tts.first-u)*1000)
            with wave.open(io.BytesIO(old)) as raw:
                assert raw.readframes(raw.getnframes()) == audio, "raw PCM mismatch"
            old = apply_wav_delivery(old,postprocess=True)
            begin = time.perf_counter()
            _,audio = tts.call(model_text=prepared,tempo=tempo,delivery=True)
            print("delivery including accent ms",round((time.perf_counter()-begin+accent_done-u)*1000))
            (out / f"{i}-python.wav").write_bytes(old)
            with wave.open(str(out / f"{i}-rust.wav"), "wb") as f:
                f.setparams((1,2,44100,0,"NONE",""))
                f.writeframes(audio)
            with wave.open(io.BytesIO(old)) as f:
                a = np.frombuffer(f.readframes(f.getnframes()), "<i2").astype(float)
            b = np.frombuffer(audio, "<i2").astype(float)
            n = min(len(a),len(b))
            assert len(a)==len(b) and np.max(np.abs(a-b))<=3
            print("max PCM difference",np.max(np.abs(a-b)))
            print(i, prepared, "first ms",first_ms, "samples",len(a),len(b),"corr",np.corrcoef(a[:n],b[:n])[0,1],
                  "ms py/rs",round((u-t)*1000),round((v-u)*1000))
        print("Python TTS process MiB",round(py.memory_info().private/2**20,2),"cpu seconds",cpu(py)-started)
        accent.close()
        tts.close()
