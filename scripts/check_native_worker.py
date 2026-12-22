"""Exercise the actual packaged ORT loader with digital silence and no developer PATH."""
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


def check(directory: Path):
    worker = directory.resolve() / "core/iris-model.exe"
    with tempfile.TemporaryDirectory(prefix="iris-worker-") as work:
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "SystemDrive")}
        env.update(TEMP=work, TMP=work, LOCALAPPDATA=work, USERPROFILE=work, APPDATA=work,
                   PATH=str(Path(env["SystemRoot"]) / "System32"))
        header = b'{"id":1,"op":"reset"}'
        frame = struct.pack("<II", len(header), 1024) + header + bytes(1024)
        out = subprocess.run([worker, "vad", work, "1"], input=frame, stdout=subprocess.PIPE,
                             cwd=work, env=env, timeout=30, check=True).stdout
        h, b = struct.unpack_from("<II", out)
        data = json.loads(out[8:])
        if (b or len(out) != h + 8 or data["id"] != 1 or len(data["scores"]) != 1
                or not 0 <= data["scores"][0] <= 1):
            raise ValueError("Invalid native VAD response")
        print("Native Silero VAD passed with isolated PATH.")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
