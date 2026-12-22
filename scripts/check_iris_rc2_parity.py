"""End-to-end functional parity verification for Iris 0.10.0-rc.2 (Rust Core).

Starts an isolated iris-core.exe with a mock local OpenAI-compatible LLM server
and a disposable temporary profile. Never uses real microphones, speakers, or paid APIs.
"""

from __future__ import annotations

import argparse
import json
import os
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import httpx

ROOT = Path(__file__).resolve().parents[1]


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class MockState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.requests: list[dict] = []
        self.next_reply: dict | None = None

    def set_reply(self, payload: dict) -> None:
        with self.lock:
            self.next_reply = payload


def make_handler(state: MockState):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format, *args):  # noqa: A002
            return

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length) if length else b"{}"
            body = json.loads(raw.decode("utf-8"))
            with state.lock:
                state.requests.append(body)
                if state.next_reply is not None:
                    content_obj = state.next_reply
                    state.next_reply = None
                else:
                    content_obj = {
                        "reply": "Принято, я на связи.",
                        "emotion": "neutral",
                        "intensity": 0.4,
                    }

            content = json.dumps(content_obj, ensure_ascii=False)
            resp = {
                "id": "mock-1",
                "object": "chat.completion",
                "model": body.get("model", "deepseek-flash"),
                "choices": [
                    {
                        "index": 0,
                        "message": {"role": "assistant", "content": content},
                        "finish_reason": "stop",
                    }
                ],
                "usage": {
                    "prompt_tokens": 120,
                    "completion_tokens": 30,
                    "total_tokens": 150,
                    "prompt_cache_hit_tokens": 40,
                    "prompt_cache_miss_tokens": 80,
                },
            }
            data = json.dumps(resp, ensure_ascii=False).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    return Handler


def start_core(exe: Path, tmpdir: str, env: dict, core_port: int, token: str):
    env = dict(env, NEUROASIST_PORT=str(core_port))
    creds = json.dumps({"deepseek_api_key": "mock-key", "coding_api_key": "mock-coding-key"}) + "\n"
    proc = subprocess.Popen(
        [str(exe)],
        cwd=tmpdir,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    assert proc.stdin is not None
    proc.stdin.write(creds.encode("utf-8"))
    proc.stdin.flush()
    proc.stdin.close()
    client = httpx.Client(
        base_url=f"http://127.0.0.1:{core_port}",
        headers={"x-neuroasist-token": token},
        trust_env=False,
        timeout=10.0,
    )
    for _ in range(200):
        assert proc.poll() is None, f"iris-core exited early: {proc.returncode}"
        try:
            if client.get("/health").status_code == 200:
                return proc, client
        except httpx.TransportError:
            pass
        time.sleep(0.05)
    client.close()
    raise TimeoutError("iris-core did not become ready")


def stop_core(proc: subprocess.Popen, client: httpx.Client) -> None:
    try:
        client.post("/internal/shutdown")
    except Exception:
        pass
    client.close()
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.terminate()
        proc.wait(timeout=5)


def run_checks(exe: Path) -> None:
    state = MockState()
    mock_port = free_port()
    server = ThreadingHTTPServer(("127.0.0.1", mock_port), make_handler(state))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    try:
        with tempfile.TemporaryDirectory(prefix="iris-rc2-parity-") as tmpdir:
            profile = Path(tmpdir)
            token = uuid.uuid4().hex
            env = {
                k: os.environ[k]
                for k in ("SystemRoot", "WINDIR", "SystemDrive")
                if k in os.environ
            }
            env.update(
                TEMP=tmpdir,
                TMP=tmpdir,
                APPDATA=tmpdir,
                LOCALAPPDATA=tmpdir,
                USERPROFILE=tmpdir,
                PATH=os.environ.get("SystemRoot", r"C:\Windows") + r"\System32",
                NEUROASIST_APP_DATA_DIR=tmpdir,
                NEUROASIST_DESKTOP_TOKEN=token,
                NEUROASIST_SAFE_MODE="1",
                NEUROASIST_CREDENTIALS_STDIN="1",
                DEEPSEEK_BASE_URL=f"http://127.0.0.1:{mock_port}",
                DEEPSEEK_MODEL="deepseek-flash",
                SEMANTIC_RETRIEVAL_ENABLED="false",
                VOICE_PRELOAD_STT_MODEL="false",
                VOICE_PRELOAD_TTS_MODEL="false",
                VOICE_TTS_ENABLED="false",
                IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-rc2-parity-" + uuid.uuid4().hex,
                NO_PROXY="127.0.0.1,localhost",
            )

            proc, client = start_core(exe, tmpdir, env, free_port(), token)
            try:
                # 1. Core readiness & UI contracts
                readiness = client.get("/readiness").json()
                assert readiness.get("phase") in ("ready", "text_ready"), readiness
                avatar = client.get("/avatar/status").json()
                assert avatar.get("protocol_version") == 2, avatar
                assert avatar.get("broadcast_policy") == "all", avatar
                overlay = client.get("/avatar/overlay").json()
                assert overlay.get("subtitle_position") == "below", overlay
                env_status = client.get("/environment/status").json()
                assert env_status.get("status") == "active", env_status
                assert "ambient_header" in env_status, env_status
                search_chk = client.post("/environment/search/check", json={"provider": "deepseek"})
                assert search_chk.status_code == 200, search_chk.text
                models = client.get("/models").json()
                for m in models.get("models", []):
                    assert m.get("status") != "missing", m

                # 2. Dev-mode gating (403 without developer_mode_enabled)
                assert client.get("/conversation/state/debug").status_code == 403
                assert client.get("/meme-library").status_code == 403
                assert client.get("/opinions").status_code == 403

                assert client.patch("/settings/runtime", json={"developer_mode_enabled": True}).status_code == 200

                # 3. Character state lifecycle: insult -> offended -> reflection -> apology -> forgiveness -> reset
                session_id = client.post("/conversation/session").json()["session_id"]

                state.set_reply({
                    "reply": "Мне неприятно такое слышать.",
                    "emotion": "hurt",
                    "intensity": 0.85,
                    "cognitive_appraisal": {
                        "patience": 0.25,
                        "offended": True,
                        "boundary_violation": "severe",
                        "grievance_cause": "грубое оскорбление",
                    },
                })
                assert client.post("/chat", json={"session_id": session_id, "message": "ты тупая и бесполезная"}).status_code == 200

                cstate = client.get("/conversation/state").json()
                assert cstate["mood"]["primary_emotion"] in ("hurt", "anger", "irritation"), cstate
                cdebug = client.get("/conversation/state/debug").json()
                assert cdebug["affect"]["offended"] is True, cdebug
                events = client.get("/conversation/state/events").json()
                assert any(e["event_kind"] == "insult" for e in events["events"]), events
                refs = client.get("/conversation/state/reflections").json()
                assert len(refs["reflections"]) >= 1, refs
                ref_id = refs["reflections"][0]["id"]

                rset = client.get("/conversation/state/reflections/settings").json()
                assert "reflections_enabled" in rset and "reflection_min_significance" in rset
                r = client.patch("/conversation/state/reflections/settings", json={"reflection_min_significance": 0.6})
                assert r.status_code == 200 and r.json()["reflection_min_significance"] == 0.6
                assert client.delete(f"/conversation/state/reflections/{ref_id}").status_code == 200

                state.set_reply({"reply": "Ладно, проехали.", "emotion": "grateful", "intensity": 0.6})
                assert client.post("/chat", json={"session_id": session_id, "message": "извини, я был не прав"}).status_code == 200
                state.set_reply({"reply": "Рада, что всё хорошо!", "emotion": "happy", "intensity": 0.75})
                assert client.post("/chat", json={"session_id": session_id, "message": "спасибо, ты лучшая"}).status_code == 200
                cdebug2 = client.get("/conversation/state/debug").json()
                assert cdebug2["affect"]["offended"] is False, cdebug2

                assert client.get(f"/conversation/debug/{session_id}").status_code == 200
                assert client.post("/conversation/state/mood/reset").status_code == 200
                assert client.post("/conversation/state/relationship/reset").status_code == 200

                # 4. Meme library CRUD
                memes = client.get("/meme-library").json()
                assert len(memes["items"]) == 8, f"Expected 8 curated meme seeds, got {len(memes['items'])}"
                added = client.post(
                    "/meme-library",
                    json={
                        "name": "RC2 Тест мем",
                        "summary": "Описание тестового мема для проверки функционального паритета RC2.",
                        "tags": "тест паритет rc2",
                        "source": "https://example.com/rc2-meme",
                    },
                )
                assert added.status_code == 201, added.text
                mid = added.json()["item"]["id"]
                assert client.patch(f"/meme-library/{mid}", json={"enabled": False}).json()["item"]["enabled"] is False
                assert client.delete(f"/meme-library/{mid}").status_code == 200

                # 5. Opinions CRUD, conflict 409, revisions, history, toggle
                ops = client.get("/opinions").json()
                assert any(o["id"] == "identity-russia" for o in ops["items"]), ops
                created_op = client.post(
                    "/opinions",
                    json={
                        "topic": "Кофе",
                        "stance": "Люблю фильтр-кофе без сахара.",
                        "reason": "Чистый вкус",
                        "aliases": ["эспрессо"],
                        "id": None,
                        "expected_revision": 0,
                    },
                )
                assert created_op.status_code == 200, created_op.text
                oid = created_op.json()["item"]["id"]
                dup = client.post(
                    "/opinions",
                    json={
                        "topic": "Кофе",
                        "stance": "Ненавижу кофе.",
                        "reason": "Проверка конфликта",
                        "aliases": [],
                        "id": None,
                        "expected_revision": 0,
                    },
                )
                assert dup.status_code == 409, (dup.status_code, dup.text)
                rev = client.post(
                    "/opinions",
                    json={
                        "topic": "Кофе",
                        "stance": "Люблю фильтр-кофе и иногда капучино.",
                        "reason": "Расширила вкус",
                        "aliases": [],
                        "id": oid,
                        "expected_revision": 1,
                    },
                )
                assert rev.status_code == 200 and rev.json()["item"]["revision"] == 2, rev.text
                hist = client.get(f"/opinions/{oid}/history").json()
                assert len(hist["items"]) == 2, hist
                assert client.patch(f"/opinions/{oid}", json={"enabled": False, "revision": 1}).status_code == 409
                assert client.patch(f"/opinions/{oid}", json={"enabled": False, "revision": 2}).status_code == 200

                # 6. Dialogue word feedback persisted in speech_discouraged_words
                state.set_reply({"reply": "Хорошо, учту.", "emotion": "neutral", "intensity": 0.3})
                assert client.post("/chat", json={"session_id": session_id, "message": "говори слово блять поменьше"}).status_code == 200
                pub_settings = client.get("/settings/public").json()
                assert "бля" in pub_settings.get("speech_discouraged_words", []), pub_settings

                # 7. Usage & LLM telemetry
                usage = client.get("/conversation/usage").json()
                assert "active_seconds" in usage and "tracking_started_at" in usage, usage
                llm_usage = client.get("/debug/llm/usage").json()
                assert "5m" in llm_usage and "24h" in llm_usage, llm_usage
                stats = client.get("/debug/llm/stats?timeframe=24h").json()
                assert stats["request_count"] >= 1, stats
                total_tokens = client.get("/debug/llm/total-tokens").json()
                assert total_tokens["total_tokens"] > 0, total_tokens
                records = client.get("/debug/llm/records?limit=10").json()
                assert len(records["items"]) >= 1, records
                reset_tel = client.post("/debug/llm/reset").json()
                assert reset_tel["total_tokens"] == 0, reset_tel
            finally:
                stop_core(proc, client)

            # Offline SQLite seed (iris-core uses exclusive locking by design)
            db_path = profile / "data" / "neuroasist.sqlite3"
            now_s = "2026-12-22T12:00:00Z"
            conn = sqlite3.connect(db_path)
            try:
                conn.execute(
                    "INSERT INTO memory_items(id,relationship_id,scope,kind,subject,predicate,value_text,canonical_text,search_text,importance,confidence,sensitivity,status,user_locked,source_message_ids_json,extractor_version,slot_key,created_at,updated_at) "
                    "VALUES('m_tea','primary','user_profile','preference','user','likes_drink','чай','user likes чай','чай напиток',0.7,0.9,'normal','active',0,'[\"msg_shared\"]','rc2-test','pref.drink',?,?)",
                    (now_s, now_s),
                )
                conn.execute(
                    "INSERT INTO memory_items(id,relationship_id,scope,kind,subject,predicate,value_text,canonical_text,search_text,importance,confidence,sensitivity,status,user_locked,source_message_ids_json,extractor_version,slot_key,created_at,updated_at) "
                    "VALUES('m_cat','primary','user_profile','fact','user','has_pet','кот','user has кот','кот питомец',0.7,0.9,'normal','active',0,'[\"msg_shared\"]','rc2-test','pet.cat',?,?)",
                    (now_s, now_s),
                )
                conn.execute(
                    "INSERT INTO memory_topics(id,relationship_id,topic_key,title,summary_text,status,created_at,updated_at) "
                    "VALUES('t_rc2','primary','rust','Rust migration','Porting Iris','active',?,?)",
                    (now_s, now_s),
                )
                conn.execute(
                    "INSERT INTO memory_commitments(id,relationship_id,kind,title,status,user_locked,created_at,updated_at) "
                    "VALUES('c_rc2','primary','task','Finish RC2','open',0,?,?)",
                    (now_s, now_s),
                )
                conn.execute(
                    "INSERT INTO coding_tasks(id,session_id,objective,model,project_root,workspace_name,context_files_json,status,cancellation_requested,created_at,updated_at) "
                    "VALUES('0123456789abcdef0123456789abcdef',?,'Test task','deepseek-flash','','default','[]','running',0,?,?)",
                    (session_id, now_s, now_s),
                )
                conn.execute(
                    "INSERT INTO coding_tasks(id,session_id,objective,model,project_root,workspace_name,context_files_json,status,cancellation_requested,created_at,updated_at) "
                    "VALUES('fedcba9876543210fedcba9876543210',?,'Done task','deepseek-flash','','default','[]','cancelled',0,?,?)",
                    (session_id, now_s, now_s),
                )
                conn.commit()
            finally:
                conn.close()

            # Restart core to verify persistence + memory suppression + coding wait/clear
            proc, client = start_core(exe, tmpdir, env, free_port(), token)
            try:
                # 8. Memory diagnostics, index status, context exclude, suppression isolation
                diag = client.get("/memory/diagnostics").json()
                assert "capabilities" in diag and "active_by_namespace" in diag and "integrity" in diag, diag
                idx = client.get("/memory/index/status").json()
                assert idx["state"] == "healthy" and idx["backend"] == "sqlite", idx

                assert client.delete("/memory/m_tea").status_code == 200
                mem_list = client.get("/memory?status=active").json()["items"]
                active_ids = {m["id"] for m in mem_list}
                assert "m_tea" not in active_ids and "m_cat" in active_ids, active_ids
                assert client.post("/memory/m_tea/restore").status_code == 200
                mem_list2 = client.get("/memory?status=active").json()["items"]
                assert "m_tea" in {m["id"] for m in mem_list2}

                assert client.patch("/memory/topics/t_rc2", json={"summary": "Porting Iris to Rust RC2"}).status_code == 200
                assert client.patch("/memory/commitments/c_rc2", json={"status": "completed"}).status_code == 200

                msgs = client.get("/timeline/messages?limit=10").json()["items"]
                assistant_msg = next(m for m in msgs if m["role"] == "assistant")
                assert client.get(f"/memory-context/{assistant_msg['id']}").status_code == 200
                assert client.post("/memory-context/exclude-next", json={"memory_id": "m_cat", "session_id": session_id}).status_code == 200

                # 9. Timeline, episodes, maintenance preview, range delete
                preview = client.get("/maintenance/preview").json()
                assert preview["messages"] >= 2 and preview["episodes"] >= 1, preview
                ctx_r = client.get(f"/timeline/messages/{assistant_msg['id']}/context")
                assert ctx_r.status_code == 200 and len(ctx_r.json()["items"]) >= 1, ctx_r.text
                eps = client.get("/episodes").json()["items"]
                assert len(eps) >= 1, eps
                assert client.get(f"/episodes/{eps[0]['id']}").status_code == 200
                assert client.post("/episodes/current/close").status_code == 200
                assert client.delete("/timeline/range?before=2000-01-01T00:00:00Z").json()["deleted"] == 0

                # 10. Coding Agent contracts (with seeded active + cancelled tasks)
                img = client.get("/coding/image").json()
                assert "docker_image_name" in img and "prepare" in img, img
                assert client.patch("/skills/plugins/unknown-plugin", json={"enabled": True}).status_code == 404
                assert client.patch("/skills/plugins/coding-agent", json={"enabled": True}).status_code == 200
                assert client.patch("/settings/runtime", json={"coding_auto_delegate": True}).status_code == 200
                cstatus = client.get("/coding/status").json()
                assert cstatus["auto_delegate"] is True, cstatus

                busy = client.patch("/skills/plugins/coding-agent", json={"enabled": False})
                assert busy.status_code == 409 and busy.json()["detail"]["code"] == "skill_busy", busy.text
                wait_res = client.patch("/skills/plugins/coding-agent", json={"enabled": False, "when_active": "wait"})
                assert wait_res.status_code == 200 and wait_res.json()["disabling"] is True, wait_res.text

                cleared = client.delete("/coding/tasks").json()
                assert cleared["deleted"] >= 1, cleared
            finally:
                stop_core(proc, client)
    finally:
        server.shutdown()
        server.server_close()
    print("OK: check_iris_rc2_parity passed all assertions")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "exe",
        nargs="?",
        default=str(ROOT / "apps/iris-core/target/release/iris-core.exe"),
    )
    args = parser.parse_args()
    exe = Path(args.exe).resolve()
    if not exe.is_file():
        print(f"Missing iris-core binary: {exe}", file=sys.stderr)
        return 2
    run_checks(exe)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
