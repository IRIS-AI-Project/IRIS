"""Stage two. Disposable v22 profiles, loopback LLM, no installed user data."""
import json
import sqlite3
import struct
import tempfile
import threading
import time
from contextlib import closing, ExitStack
from datetime import datetime, timedelta, timezone
from pathlib import Path
import sys

import check_iris_rust_core as base

sys.path.insert(0, str(base.ROOT))
from apps.backend.app.agents.character.prompts import character_json_prompt, character_live_prompt
from apps.backend.app.memory.service import MemoryService
from apps.backend.app.runtime.settings import RuntimeSettings
from apps.backend.app.semantic.embedding import HashEmbeddingProvider
from apps.backend.app.semantic.vector_index import SqliteVecIndex
from apps.backend.app.storage.timeline import TimelineStore

CASES = [
    ("зелёный чай с жасмином", "чай с жасмином"),
    ("лыжные походы по Карелии", "лыжный поход"),
    ("кошка по имени Луна", "Луна"),
    ("пианино и классическая музыка", "пианино"),
    ("домашний лимонад", "лимонада"),
    ("разработка на Rust", "Rust"),
    ("настольный теннис", "тенис"),
    ("горный велосипед", "велосипедом"),
    ("кофе с молоком", "кофе"),
    ("ирисы в саду", "цветы"),
    ("blueberry pie", "blueberries"),
    ("фотографии северного сияния", "северное сияние"),
]
BINARY = base.ROOT / "apps/iris-core/target/release/iris-core.exe"


def fixture(profile, size):
    db = base.initialize_profile(profile)
    settings = profile / "settings.json"
    data = json.loads(settings.read_text())
    data["settings"]["memory_enabled"] = True
    data["settings"]["skill_plugins"] = {"coding-agent": True}
    settings.write_text(json.dumps(data))
    store = TimelineStore(db)
    for i, (text, _) in enumerate(CASES):
        store.create_memory(dict(scope="user_profile", kind="preference", subject="user",
                            predicate="likes", value_text=text, confidence=.95, importance=.8,
                            user_locked=True), actor="user")
    with closing(sqlite3.connect(db)) as conn, conn:
        for i in range(size):
            text = f"Экспонат музея под номером {i}"
            conn.execute("""INSERT INTO memory_items(id,relationship_id,scope,kind,subject,predicate,
             value_text,canonical_text,search_text,extractor_version,created_at,updated_at,user_locked)
             VALUES(?,'primary','user_profile','preference','user','likes',?,?,?,'fixture',?,?,1)""",
                         (f"extra-{i}", text, text, text, "2026-01-01", "2026-01-01"))
            conn.execute("INSERT INTO memory_fts VALUES(?,?)", (f"extra-{i}", text))
    return db, store


def score(search):
    results = [search(q) for _, q in CASES]
    return [sum(text in items[:k] for (text, _), items in zip(CASES, results)) for k in (1, 3)]


def run(bench):
    root = base.ROOT / "apps/iris-core/src"
    for name, expected in [("json", character_json_prompt(include_memory_protocol=False)),
                           ("live", character_live_prompt()), ("memory", character_json_prompt())]:
        assert (root / f"{name}.txt").read_text(encoding="utf-8") == expected
    with tempfile.TemporaryDirectory() as d, base.ThreadingHTTPServer(("127.0.0.1", 0), base.FixtureProvider) as server, ExitStack() as stack:
        stack.callback(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{server.server_port}"
        profile = Path(d) / "profile"
        db, store = fixture(profile, 1000)
        coding = store.create_coding_task(objective="test only", model="fixture",
                                          project_root=str(profile), workspace_name="fixture")
        model = HashEmbeddingProvider()
        index = SqliteVecIndex(db, model, store.semantic_index_items)
        index.rebuild_sync("memory")
        service = MemoryService(store, RuntimeSettings(), vector_index=index, semantic_enabled=True)
        print("Python hit@1,3", score(lambda q: [v["value_text"] for v in service.retrieve(q, 8)]), flush=True)

        def start():
            return base.running_core("rust", profile, url, BINARY, semantic=True)

        with start() as (client, process, _, _):
            def api(method, path, **kwargs):
                return base.checked_json(client, method, path, **kwargs)

            def recall(q):
                return [v["value_text"] for v in api("GET", "/memory/retrieval/explain", params={"q": q})["items"]]

            if bench:
                print("loaded idle", base.resource_sample(process))
            assert api("POST", "/memory/reindex")["indexed"] == 1012
            print("Rust hit@1,3", score(recall), flush=True)
            session = api("POST", "/conversation/session")["session_id"]

            def chat(text):
                return api("POST", "/chat", json={"session_id": session, "message": text})

            chat("Мне нравится калина")
            data = api("GET", "/memory?q=калина")["items"]
            assert data, data
            path = "/memory/" + data[0]["id"]
            chat("калина")
            assert "likes калина" in str(server.last_messages)
            api("PATCH", path, json={"value_text": "брусника"})
            assert "брусника" in recall("брусника")
            api("DELETE", path)
            assert "брусника" not in recall("брусника")
            api("POST", path + "/restore")
            assert "брусника" in recall("брусника")
            assert len(api("GET", path + "/audit")["items"]) >= 4
            api("PATCH", "/settings/runtime", json={"memory_incognito": True})
            assert not recall("брусника")
            chat("брусника")
            assert "likes брусника" not in str(server.last_messages)
            api("PATCH", "/settings/runtime", json={"memory_incognito": False})
            upload = "fixture-file-12345678"
            api("POST", "/documents", data={"session_id": session, "upload_id": upload},
                files={"file": ("sample.md", "контрольный код 7722413".encode())})
            chat("Какой код?")
            assert "7722413" in str(server.last_messages)
            api("DELETE", "/documents/" + upload, params={"session_id": session})
            cloud = "fixture-cloud-1234567"
            api("POST", "/documents", data={"session_id": session, "upload_id": cloud},
                files={"file": ("sample.docx", b"test-file")})
            chat("Опиши вложение")
            assert server.last_messages[-1]["content"][0]["file_id"] == "file-test"
            api("DELETE", "/documents/" + cloud, params={"session_id": session})
            assert server.deleted_file == "/files/file-test"
            assert api("GET", "/skills")["reminders_installed"]
            for enabled in (False, True):
                assert api("PATCH", "/skills/reminders", json={"enabled": enabled})["enabled"] == enabled
            editor = "/skills/text-editor"
            state = api("PATCH", editor, json={"enabled": True})
            payload = {"revision": state["revision"], "instruction": "fix", "text": "editor-fixture",
                       "cloud_consent": True}
            assert api("POST", editor + "/edit", json=payload)["text"] == "edited"
            api("PATCH", editor, json={"enabled": False})
            assert client.post(editor + "/edit", json=payload).status_code == 409
            assert "items" in api("GET", "/memory/conflicts")
            assert api("GET", "/timeline/journal")["items"]
            assert api("GET", "/timeline/journal/overview")["count"]
            if bench:
                for i in range(2):
                    for _, query in CASES:
                        chat(query)
                        recall(query)
                    print("after", (i+1)*12, base.resource_sample(process), flush=True)

            assert api("GET", "/memory/profile")["facts"]
            assert "items" in api("GET", "/memory/topics?q=пример")
            assert "items" in api("GET", "/memory/commitments")
            extra = "/memory/extra-999"
            assert api("DELETE", extra + "/purge")["memory"]["purged"]
            assert client.delete(extra).status_code == 404
            task = "/coding/tasks/" + coding["id"]
            assert api("GET", "/coding/tasks")[0]["id"] == coding["id"]
            assert api("POST", task + "/cancel")["status"] == "cancelled"
            assert api("GET", task)["cancellation_requested"] is True
            chat("Напомни мне через 20 минут полить цветы")
            result = server.last_messages[-1]
            assert result["role"] == "tool" and json.loads(result["content"])["status"] == "scheduled", result
            reminders = api("GET", "/reminders")["items"]
            assert len(reminders) == 1
            close = "/memory/commitments/" + reminders[0]["id"] + "/close"
            assert api("POST", close)["commitment"]["status"] == "completed"
            api("PATCH", "/settings/runtime", json={"web_search_enabled": True, "news_enabled": True})
            assert chat("Поищи новости")["reply"] == "Local result."
            assert "брусника" not in str(server.last_messages)
            assert chat("Не ищи новости")["reply"] == "Fixture reply."
            api("PATCH", "/settings/runtime", json={"web_search_enabled": False})
            previous = api("GET", "/timeline/journal/overview")["latest"]["id"]
            api("POST", "/conversation/session/reset", json={"boundary_reason": "manual_reset"})
            for _ in range(60):
                if any(e["id"] == previous and e["summary_status"] == "summarized"
                       for e in api("GET", "/timeline/journal")["items"]):
                    break
                time.sleep(.05)
            else:
                raise AssertionError("Summary worker did not finish")

            def reminder(seconds):
                due = datetime.now(timezone.utc) + timedelta(seconds=seconds)
                return api("POST", "/reminders", json={"title": "fixture", "due_at": due.isoformat()})
            cancelled = reminder(10)
            api("PATCH", "/reminders/" + cancelled["id"], json={"status": "cancelled"})
            target = reminder(1.5)
        with start() as (client, _, _, _):
            time.sleep(2)
            due = api("GET", "/reminders?due_only=true")["items"]
            assert [v["id"] for v in due] == [target["id"]], due
            assert api("POST", "/reminders/" + target["id"] + "/ack",
                       json={"delivery_token": due[0]["delivery_token"]})["acknowledged"]
            assert not api("GET", "/reminders?due_only=true")["items"]
        store.init_db()
        assert store.list_memories(query="брусника")[0]["value_text"] == "брусника"
        with closing(sqlite3.connect(db)) as conn:
            rows = conn.execute("SELECT summary_text FROM episode_summaries WHERE episode_id=?", (previous,)).fetchall()
            assert len(rows) == 1 and "Какой код?" not in rows[0][0], rows
            assert conn.execute("PRAGMA quick_check").fetchone()[0] == "ok"
            assert not conn.execute("PRAGMA foreign_key_check").fetchall()
            assert not conn.execute("SELECT 1 FROM conversation_messages WHERE content LIKE '%7722413%'").fetchall()
            assert conn.execute("SELECT count(*) FROM memory_evidence WHERE entity_id=?", (data[0]["id"],)).fetchone()[0] == 2
            assert not conn.execute("SELECT id FROM iris_recall WHERE id='extra-999'").fetchall()
            assert conn.execute("SELECT COUNT(*) FROM iris_recall").fetchone()[0] >= 1011
            for text, blob in conn.execute("SELECT search_text,vector FROM memory_items JOIN iris_recall USING(id)"):
                assert max(abs(x-y) for x,y in zip(model.embed(text), struct.unpack("<256f", blob))) < 1e-6

        print("OK")


if __name__ == "__main__":
    run("--bench" in sys.argv)
