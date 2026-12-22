"""Round-trip a synthetic Windows profile with the specified iris-core.exe."""

import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

import httpx


def check(exe: Path):
    with tempfile.TemporaryDirectory(prefix="iris-native-check-") as name:
        root = Path(name)
        env = {
            k: os.environ[k]
            for k in ("SystemRoot", "WINDIR", "SystemDrive")
            if k in os.environ
        }
        env.update(
            TEMP=name,
            TMP=name,
            APPDATA=name,
            LOCALAPPDATA=name,
            USERPROFILE=name,
            PATH=os.environ["SystemRoot"] + "\\System32",
            NEUROASIST_APP_DATA_DIR=name,
            NEUROASIST_DESKTOP_TOKEN=uuid.uuid4().hex,
            NEUROASIST_SAFE_MODE="1",
            DEEPSEEK_BASE_URL="http://127.0.0.1:1",
            IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-qa-" + uuid.uuid4().hex,
        )

        def cli(option, value):
            r = subprocess.run(
                [exe, "--maintenance-" + option, value],
                capture_output=True,
                env=env,
                cwd=name,
                timeout=10,
            )
            assert r.returncode == 0, (r.stdout, r.stderr)
            return json.loads(r.stdout)

        target = cli("model-directory", str(root / "сеть тест"))["directory"]
        assert Path(target).name == "Iris-models"
        for i in range(2):
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]
            env["NEUROASIST_PORT"] = str(port)
            p = subprocess.Popen(
                [exe],
                cwd=name,
                env=env,
                stderr=subprocess.PIPE,
                stdout=subprocess.DEVNULL,
            )
            try:
                with httpx.Client(
                    base_url=f"http://127.0.0.1:{port}",
                    headers={"x-neuroasist-token": env["NEUROASIST_DESKTOP_TOKEN"]},
                    trust_env=False,
                ) as c:
                    for _ in range(500):
                        assert p.poll() is None, p.stderr.read()
                        try:
                            with socket.create_connection(
                                ("127.0.0.1", port), timeout=0.01
                            ):
                                break
                        except OSError:
                            time.sleep(0.01)

                    def api(method, path, **kw):
                        r = c.request(method, path, **kw)
                        assert r.is_success, (method, path, r.status_code, r.text)
                        return r.json()

                    assert api("GET", "/models")["directory"] == target
                    api("GET", "/memory/diagnostics")
                    if not i:
                        for kind, key, value in [
                            ("voice-style", "voice_tts_style", "calm"),
                            (
                                "voice-expression",
                                "voice_tts_expression_level",
                                "natural",
                            ),
                        ]:
                            assert (
                                api("PATCH", "/settings/" + kind, json={key: value})[
                                    key
                                ]
                                == value
                            )
                        for path, body in [
                            ("stt-terms", {"terms": {"Ирис": ["айрис"]}}),
                            ("pronunciations", {"pronunciations": {"Iris": "Ирис"}}),
                        ]:
                            api("PUT", "/settings/" + path, json=body)
                            result = api("GET", "/settings/" + path)
                            assert all(
                                result[k][a] == b
                                for k, v in body.items()
                                for a, b in v.items()
                            )
                            assert (
                                path != "pronunciations"
                                or "OpenAI" in result["pronunciations"]
                            )
                        backup = api("POST", "/backups")["name"]
                        assert api("GET", "/backups")[0]["name"] == backup
                        assert c.delete("/backups/settings.json").status_code == 422
                        assert api("DELETE", "/timeline/history")["deleted"] == 0
                        assert api("POST", "/memory/clear", json={})["deleted"] == 0
                        assert api("POST", "/memory/reset-all")["messages"] == 0
                    else:
                        assert (
                            api("GET", "/settings/pronunciations")["pronunciations"][
                                "Iris"
                            ]
                            == "Ирис"
                        )
                        assert (
                            api("GET", "/settings/public")["voice_tts_style"] == "calm"
                        )
                        api("DELETE", "/backups/" + backup)
                        assert len(api("GET", "/backups")) == 1
                    api("POST", "/internal/shutdown")
                    assert p.wait(timeout=8) == 0
            finally:
                if p.poll() is None:
                    p.kill()
                    p.wait()
            if not i:
                imported = cli("import", str(root / "backups" / backup))["name"]
                assert imported != backup
                cli("restore", imported)
                assert any((root / "recovery-snapshots").iterdir())
        print(
            "PASS: no developer PATH, settings, dictionaries, model location, diagnostics, backup roundtrip/rollback snapshot, delete, restart and reset"
        )


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve())
