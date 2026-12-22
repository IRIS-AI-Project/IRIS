"""Offline v22 memory and coding contracts. The fake CLI never executes commands."""
import json
import sqlite3
import subprocess
import tempfile
import threading
import time
from contextlib import closing, ExitStack
from pathlib import Path
import check_iris_rust_core as base

class Worker(base.FixtureProvider):
    def do_POST(self):
        messages = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["messages"]
        system = messages[0]["content"]
        if "Coding Agent" in system:
            if len(messages) == 2:
                answer = dict(action="write_file", path="test.py", content="print(42)\n")
            elif len(messages) == 4:
                answer = dict(action="finish", summary="premature")
            elif len(messages) == 6:
                assert "requires a successful" in str(messages)
                answer = dict(action="run_command", argv=["python", "-m", "pytest"])
            else:
                assert "fixture-docker" in str(messages)
                answer = dict(action="finish", summary="review", tests="fixture")
        elif "архивист" in system:
            dialogue = json.loads(messages[-1]["content"])["DIALOGUE"]
            user_entries = [e for e in dialogue if isinstance(e, dict) and e.get("role") == "U"]
            if user_entries:
                source, text = user_entries[-1]["id"], user_entries[-1]["text"]
            elif isinstance(dialogue[-1], dict):
                source, text = dialogue[-1]["id"], dialogue[-1]["text"]
            else:
                source, text = dialogue[-1]
            known = json.loads(messages[-1]["content"])["KNOWN"]
            prior = next((v["id"] for v in known if v["predicate"] == "likes"), None)
            fruit = "вишни" if "вишни" in text else "рябины"
            answer = {"facts": [dict(kind="preference", predicate="likes", value_text=fruit,
                        cardinality="single", supersedes_id=prior,
                        confidence=.98, importance=.8, source_message_ids=[source])],
                      "topics":[dict(title="рябины",source_message_ids=[source])]}
        elif "дневник" in system:
            self.server.reflected=True
            answer = {"text":"Мне понравился наш разговор. Я запомнила эту встречу."}
        else:
            answer = {"reply":"Fixture","intent":"casual_chat"}
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"choices":[{"message":{"content":json.dumps(answer)},
                                               "finish_reason":"stop"}]}).encode())

def wait_for(fn):
    for _ in range(150):
        result = fn()
        if result:
            return result
        time.sleep(.1)
    raise AssertionError("Worker timeout")

def run():
    with tempfile.TemporaryDirectory() as d, base.ThreadingHTTPServer(("127.0.0.1",0),Worker) as server, ExitStack() as stack:
        threading.Thread(target=server.serve_forever,daemon=True).start()
        stack.callback(server.shutdown)
        root = Path(d)
        cli = root/"fake.rs"
        cli.write_text('fn main(){let a=std::env::args().collect::<Vec<_>>(); if a[1]=="run"{assert!(a.iter().any(|s|s=="--read-only"));assert!(a.iter().any(|s|s=="none"));println!("fixture-docker");}else{assert_eq!(a[1],"image");}}')
        subprocess.run(["rustc",str(cli),"-o",str(root/"docker.exe")],check=True)
        project = root/"project"
        project.mkdir()
        target = project/"test.py"
        target.write_text("before")
        profile = root/"profile"
        db = base.initialize_profile(profile)
        (profile/"settings.json").write_text(json.dumps({"schema_version":1,"settings":{
            "memory_enabled":True,"reflections_enabled":True,"web_search_enabled":False,
            "weather_enabled":False,"news_enabled":False,"skill_plugins":{"coding-agent":True}}}))

        def start():
            return base.running_core("rust",profile,f"http://127.0.0.1:{server.server_port}",
                base.ROOT/"apps/iris-core/target/release/iris-core.exe",coding_fixture=root)
        with start() as (c,*_):
            def api(method,path,**kwargs):
                return base.checked_json(c,method,path,**kwargs)
            session = api("POST","/conversation/session")["session_id"]
            reply = api("POST","/chat",json={"session_id":session,"message":"Запомни, я люблю ягоды рябины"})
            wait_for(lambda:api("GET","/memory?q=рябины")["items"])
            assert api("GET","/memory/topics?q=рябины")["items"]
            api("POST","/chat",json={"session_id":session,"message":"Запомни, теперь я люблю ягоды вишни"})
            wait_for(lambda:api("GET","/memory?q=вишни")["items"])
            assert not api("GET","/memory?q=рябины&status=active")["items"]
            api("POST","/chat",json={"session_id":session,"message":"Запомни, я люблю ягоды рябины"})
            wait_for(lambda:api("GET","/memory/conflicts")["items"])
            assert c.post("/coding/tasks",json={"objective":"test","project_root":str(root)}).status_code==409
            assert api("POST","/coding/projects",json={"path":str(project)})["allowed_project_roots"]
            def review():
                task = api("POST","/coding/tasks",expected=201,json={"objective":"write test","project_root":str(project)})
                route = "/coding/tasks/"+task["id"]
                state = wait_for(lambda: (v if (v:=api("GET",route))["status"] not in ("pending","running") else None))
                assert state["status"]=="review_ready", state
                assert "+print(42)" in state["patch_text"]
                return route
            route = review()
            assert target.read_text()=="before"
            target.write_text("local edit")
            assert c.post(route+"/apply").status_code==409
            assert target.read_text()=="local edit"
            route = review()
            assert api("POST",route+"/apply")["status"]=="applied"
            assert target.read_text().strip()=="print(42)"
            assert not api("PATCH","/skills/plugins/coding-agent",json={"enabled":False})["enabled"]
            assert c.get("/coding/tasks").status_code==409
        with closing(sqlite3.connect(db)) as conn, conn:
            conn.execute("""INSERT INTO character_state_events(id,relationship_id,event_kind,confidence,intensity,
             cause_message_ids_json,delta_json,created_at) VALUES('fixture-event','primary','praise',1,.9,?,'{}',datetime('now'))""",
             (json.dumps([reply["message_id"]]),))
        with start() as (c,*_):
            wait_for(lambda:getattr(server,"reflected",False))
            time.sleep(.25)
        with closing(sqlite3.connect(db)) as conn:
            assert conn.execute("SELECT count(*) FROM character_reflections WHERE trigger_event_id='fixture-event'").fetchone()[0]==1
        print("Memory, reflection, coding review, conflict and apply OK")
if __name__=="__main__":
    run()
