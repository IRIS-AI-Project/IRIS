"""Transitional text-only worker for the pinned full RUAccent pipeline."""
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import sys
import types

os.environ.update(HF_HUB_OFFLINE="1", USE_TORCH="0", TOKENIZERS_PARALLELISM="false")
repo = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(repo))
from apps.backend.app.voice.teratts_normalizer import normalize_for_teratts
import onnxruntime as ort


def session(path, device):
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = opts.inter_op_num_threads = 1
    opts.add_session_config_entry("session.intra_op.allow_spinning", "0")
    return ort.InferenceSession(str(path / "model.onnx"), opts, providers=["CPUExecutionProvider"])


def load(root):
    catalog = json.loads((repo / "apps/backend/app/model_manager/catalog.json").read_text("utf8"))
    entry = next(m for m in catalog if m["id"] == "teratts-v2")
    folder = root / entry["relative_path"]
    for name in ("teratts_ruaccent", "teratts"):
        file = folder / (name + ".py")
        source = file.read_bytes()
        digest = next(f["sha256"] for f in entry["files"] if f["path"] == file.name)
        if hashlib.sha256(source).hexdigest() != digest:
            raise ValueError("unexpected Tera source revision")
        module = types.ModuleType(name)
        module.__file__ = str(file)
        sys.modules[name] = module
        exec(compile(source, str(file), "exec"), module.__dict__)
    sys.modules["teratts_ruaccent"]._session = session
    runtime = types.SimpleNamespace(
        indexer=module.UnicodeIndexer(folder / "unicode_indexer.json"),
        accentizer=module.load_ruaccent(workdir=folder / "ruaccent", mode="full"),
    )
    return module, runtime


def prepare(module, runtime, request):
    text = request["text"]
    if not request.get("tagged"):
        text = normalize_for_teratts(text, request.get("pronunciations", {}))
    text = text.replace("…", "...")
    def marked(span):
        content = span[1]
        if "+" not in content:
            return span[0]
        parts = re.split(r"((?<![\w+])[а-яё+\-]*\+[а-яё+\-]+(?![\w+]))", content, flags=re.I)
        for i in range(0, len(parts), 2):
            run = parts[i]
            if re.search("[а-яё]", run, re.I):
                parts[i] = run[:len(run)-len(run.lstrip())] + runtime.accentizer.process_all(run.strip()) + run[len(run.rstrip()):]
        return "<ru>" + "".join(parts) + "</ru>"
    text = re.sub(r"<ru>(.*?)</ru>", marked, text, flags=re.S)
    return module.normalize_text(runtime, text)


if __name__ == "__main__":
    pipe = sys.stdout.buffer
    sys.stdout = sys.stderr
    module, runtime = load(Path(sys.argv[2]))
    reader = sys.stdin.buffer
    while frame := reader.read(8):
        h, b = struct.unpack("<II", frame)
        if h > 65536 or b:
            raise ValueError("invalid accent frame")
        request = json.loads(reader.read(h))
        result = {"id": request["id"]}
        try:
            if request.get("op") != "load":
                result["model_text"] = prepare(module, runtime, request)
        except Exception as exc:
            result["error"] = str(exc)
        raw = json.dumps(result, ensure_ascii=False).encode()
        pipe.write(struct.pack("<II", len(raw), 0) + raw)
        pipe.flush()
