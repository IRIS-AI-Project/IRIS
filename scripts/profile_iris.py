"""Comprehensive performance profiler for Iris (Rust Core, Desktop/WebView2, IrisTiny/Bloom, and Voice/Semantic models).

Usage:
    python scripts/profile_iris.py --app-dir <Iris-app-dir> --output <report.json> [--models-dir D:\\irisss\\Iris-models] [--ort-dll <path>] [--device cpu|directml|cuda|auto] [--skip-desktop] [--skip-tiny] [--skip-models] [--quick]

Always uses isolated temporary profiles and read-only model directories.
Never opens real microphones, speakers, or paid APIs.
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wt
import json
import math
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

import httpx

ROOT = Path(__file__).resolve().parents[1]


# ---------------------------------------------------------------------------
# Win32 Process Metrics (zero external dependencies)
# ---------------------------------------------------------------------------

PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
PROCESS_VM_READ = 0x0010


class PROCESS_MEMORY_COUNTERS_EX(ctypes.Structure):
    _fields_ = [
        ("cb", wt.DWORD),
        ("PageFaultCount", wt.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
        ("PrivateUsage", ctypes.c_size_t),
    ]


class FILETIME(ctypes.Structure):
    _fields_ = [("dwLowDateTime", wt.DWORD), ("dwHighDateTime", wt.DWORD)]


_kernel32 = ctypes.windll.kernel32
_psapi = ctypes.windll.psapi
_user32 = ctypes.windll.user32

_kernel32.OpenProcess.argtypes = [wt.DWORD, wt.BOOL, wt.DWORD]
_kernel32.OpenProcess.restype = wt.HANDLE
_kernel32.CloseHandle.argtypes = [wt.HANDLE]
_kernel32.GetProcessTimes.argtypes = [
    wt.HANDLE,
    ctypes.POINTER(FILETIME),
    ctypes.POINTER(FILETIME),
    ctypes.POINTER(FILETIME),
    ctypes.POINTER(FILETIME),
]
_kernel32.GetProcessHandleCount.argtypes = [wt.HANDLE, ctypes.POINTER(wt.DWORD)]
_psapi.GetProcessMemoryInfo.argtypes = [
    wt.HANDLE,
    ctypes.POINTER(PROCESS_MEMORY_COUNTERS_EX),
    wt.DWORD,
]
_psapi.GetProcessMemoryInfo.restype = wt.BOOL


def _ft_to_sec(ft: FILETIME) -> float:
    return ((ft.dwHighDateTime << 32) | ft.dwLowDateTime) * 1e-7


def sample_pid(pid: int) -> dict | None:
    h = _kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid)
    if not h:
        h = _kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not h:
        return None
    try:
        mem = PROCESS_MEMORY_COUNTERS_EX()
        mem.cb = ctypes.sizeof(mem)
        ok_mem = bool(_psapi.GetProcessMemoryInfo(h, ctypes.byref(mem), mem.cb))
        c, e, k, u = FILETIME(), FILETIME(), FILETIME(), FILETIME()
        ok_t = bool(_kernel32.GetProcessTimes(h, ctypes.byref(c), ctypes.byref(e), ctypes.byref(k), ctypes.byref(u)))
        handles = wt.DWORD(0)
        _kernel32.GetProcessHandleCount(h, ctypes.byref(handles))
        return {
            "pid": pid,
            "private_bytes_mb": round(mem.PrivateUsage / (1024 * 1024), 2) if ok_mem else 0.0,
            "working_set_mb": round(mem.WorkingSetSize / (1024 * 1024), 2) if ok_mem else 0.0,
            "peak_working_set_mb": round(mem.PeakWorkingSetSize / (1024 * 1024), 2) if ok_mem else 0.0,
            "cpu_seconds": (_ft_to_sec(k) + _ft_to_sec(u)) if ok_t else 0.0,
            "handles": int(handles.value),
        }
    finally:
        _kernel32.CloseHandle(h)


def list_processes_by_name_and_cmd(names: set[str], cmd_contains: str | None = None) -> list[dict]:
    flt = " or ".join(f"Name='{n}'" for n in sorted(names))
    ps = (
        f"Get-CimInstance Win32_Process -Filter \"{flt}\" | "
        f"Select-Object ProcessId, ParentProcessId, Name, ThreadCount, CommandLine | ConvertTo-Json -Compress"
    )
    res = subprocess.run(["pwsh", "-NoProfile", "-Command", ps], capture_output=True, text=True, timeout=15)
    raw = (res.stdout or "").strip()
    if not raw:
        return []
    parsed = json.loads(raw)
    if isinstance(parsed, dict):
        parsed = [parsed]
    out = []
    needle = cmd_contains.lower() if cmd_contains else None
    for row in parsed:
        cmd = (row.get("CommandLine") or "")
        if needle and needle not in cmd.lower():
            continue
        out.append(
            {
                "pid": int(row["ProcessId"]),
                "ppid": int(row.get("ParentProcessId") or 0),
                "name": row.get("Name") or "",
                "threads": int(row.get("ThreadCount") or 0),
                "cmd": cmd,
            }
        )
    return out


def gpu_vram_used_mb() -> float | None:
    try:
        res = subprocess.run(
            ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
            capture_output=True,
            text=True,
            timeout=5,
        )
        if res.returncode == 0 and res.stdout.strip():
            return float(res.stdout.strip().splitlines()[0].strip())
    except Exception:
        pass
    return None


def measure_pids_window(pids: list[int], duration_s: float) -> dict:
    logical_cpus = os.cpu_count() or 1
    t0 = time.perf_counter()
    s0 = {pid: sample_pid(pid) for pid in pids}
    time.sleep(duration_s)
    t1 = time.perf_counter()
    s1 = {pid: sample_pid(pid) for pid in pids}
    dt = max(t1 - t0, 1e-3)
    per_pid = []
    tot_priv = 0.0
    tot_ws = 0.0
    tot_peak_ws = 0.0
    tot_handles = 0
    tot_cpu_one_core = 0.0
    for pid in pids:
        a, b = s0.get(pid), s1.get(pid)
        if not a or not b:
            continue
        cpu_one_core = max(0.0, (b["cpu_seconds"] - a["cpu_seconds"]) / dt * 100.0)
        tot_priv += b["private_bytes_mb"]
        tot_ws += b["working_set_mb"]
        tot_peak_ws += b["peak_working_set_mb"]
        tot_handles += b["handles"]
        tot_cpu_one_core += cpu_one_core
        per_pid.append(
            {
                "pid": pid,
                "private_bytes_mb": b["private_bytes_mb"],
                "working_set_mb": b["working_set_mb"],
                "peak_working_set_mb": b["peak_working_set_mb"],
                "handles": b["handles"],
                "cpu_one_core_pct": round(cpu_one_core, 2),
                "cpu_total_pct": round(cpu_one_core / logical_cpus, 2),
            }
        )
    return {
        "window_s": round(dt, 2),
        "logical_cpus": logical_cpus,
        "process_count": len(per_pid),
        "private_bytes_mb": round(tot_priv, 2),
        "working_set_mb": round(tot_ws, 2),
        "peak_working_set_mb": round(tot_peak_ws, 2),
        "handles": tot_handles,
        "cpu_one_core_pct": round(tot_cpu_one_core, 2),
        "cpu_total_pct": round(tot_cpu_one_core / logical_cpus, 2),
        "processes": per_pid,
    }


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def isolated_env(tmpdir: str, *, preserve_shell_paths: bool = False, **extra: str) -> dict[str, str]:
    env = os.environ.copy()
    env.update(
        TEMP=tmpdir,
        TMP=tmpdir,
        NO_PROXY="127.0.0.1,localhost",
    )
    if not preserve_shell_paths:
        env.update(
            APPDATA=tmpdir,
            LOCALAPPDATA=tmpdir,
            USERPROFILE=tmpdir,
        )
    env.update(extra)
    return env


def find_hwnd_for_pid(target_pid: int, title_contains: str | None = None) -> int | None:
    found: list[int] = []
    EnumProc = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)

    def cb(hwnd, _):
        pid = wt.DWORD(0)
        _user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        if pid.value == target_pid and _user32.IsWindowVisible(hwnd):
            if title_contains:
                buf = ctypes.create_unicode_buffer(256)
                _user32.GetWindowTextW(hwnd, buf, 256)
                if title_contains.lower() in buf.value.lower():
                    found.append(hwnd)
            else:
                found.append(hwnd)
        return True

    _user32.EnumWindows(EnumProc(cb), 0)
    return found[0] if found else None


# ---------------------------------------------------------------------------
# Scenario A: iris-core.exe standalone
# ---------------------------------------------------------------------------

def profile_core_standalone(app_dir: Path, idle_s: float) -> dict:
    core_exe = app_dir / "core" / "iris-core.exe"
    with tempfile.TemporaryDirectory(prefix="iris-prof-core-") as tmp:
        token = uuid.uuid4().hex
        port = free_port()
        env = isolated_env(
            tmp,
            NEUROASIST_APP_DATA_DIR=tmp,
            NEUROASIST_DESKTOP_TOKEN=token,
            NEUROASIST_PORT=str(port),
            NEUROASIST_SAFE_MODE="1",
            SEMANTIC_RETRIEVAL_ENABLED="false",
            VOICE_TTS_ENABLED="false",
            IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-prof-" + uuid.uuid4().hex,
        )
        t0 = time.perf_counter()
        proc = subprocess.Popen(
            [str(core_exe)],
            cwd=str(core_exe.parent),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        client = httpx.Client(
            base_url=f"http://127.0.0.1:{port}",
            headers={"x-neuroasist-token": token},
            trust_env=False,
            timeout=5.0,
        )
        try:
            startup_ms = None
            for _ in range(300):
                if proc.poll() is not None:
                    raise RuntimeError(f"iris-core exited early: {proc.returncode}")
                try:
                    if client.get("/health").status_code == 200:
                        startup_ms = round((time.perf_counter() - t0) * 1000.0, 1)
                        break
                except httpx.TransportError:
                    pass
                time.sleep(0.01)
            if startup_ms is None:
                raise TimeoutError("iris-core did not become ready")
            # Warm one /status call
            t_st = time.perf_counter()
            client.get("/status").raise_for_status()
            status_ms = round((time.perf_counter() - t_st) * 1000.0, 1)
            time.sleep(2.0)
            idle = measure_pids_window([proc.pid], idle_s)
            procs = list_processes_by_name_and_cmd({"iris-core.exe"})
            threads = next((p["threads"] for p in procs if p["pid"] == proc.pid), None)
            idle["threads"] = threads
            return {"startup_to_health_ms": startup_ms, "first_status_ms": status_ms, "idle": idle}
        finally:
            try:
                client.post("/internal/shutdown")
            except Exception:
                pass
            client.close()
            try:
                proc.wait(timeout=8)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)


# ---------------------------------------------------------------------------
# Scenario B: Full Desktop (Iris.exe + iris-core.exe + WebView2)
# ---------------------------------------------------------------------------

def _snapshot_desktop_tree(iris_pid: int, wv_dir: str) -> dict:
    procs = list_processes_by_name_and_cmd({"Iris.exe", "iris-core.exe", "msedgewebview2.exe"})
    iris_list = [p for p in procs if p["pid"] == iris_pid]
    core_list = [p for p in procs if p["name"].lower() == "iris-core.exe" and p["ppid"] == iris_pid]
    wv_marker = wv_dir.lower()
    wv_list = [p for p in procs if p["name"].lower() == "msedgewebview2.exe" and wv_marker in p["cmd"].lower()]
    return {"iris": iris_list, "core": core_list, "webview2": wv_list}


def profile_desktop(app_dir: Path, avatar_engine: str, idle_s: float) -> dict:
    iris_exe = app_dir / "Iris.exe"
    with tempfile.TemporaryDirectory(prefix=f"iris-prof-desk-{avatar_engine}-") as tmp:
        wv_dir = str(Path(tmp) / "webview2")
        Path(tmp, "settings.json").write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "settings": {
                        "avatar_engine": avatar_engine,
                        "avatar_overlay_visible": False,
                        "voice_tts_enabled": False,
                        "fast_startup_enabled": True,
                    },
                }
            ),
            encoding="utf-8",
        )
        env = isolated_env(
            tmp,
            preserve_shell_paths=True,
            NEUROASIST_APP_DATA_DIR=tmp,
            WEBVIEW2_USER_DATA_FOLDER=wv_dir,
            IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-prof-desk-" + uuid.uuid4().hex,
        )
        t0 = time.perf_counter()
        proc = subprocess.Popen([str(iris_exe)], cwd=str(app_dir), env=env)
        try:
            core_ready_ms = None
            hwnd = None
            while time.perf_counter() - t0 < 20.0:
                if proc.poll() is not None:
                    raise RuntimeError(f"Iris.exe exited early: {proc.returncode}")
                tree = _snapshot_desktop_tree(proc.pid, wv_dir)
                if tree["core"] and core_ready_ms is None:
                    core_ready_ms = round((time.perf_counter() - t0) * 1000.0, 1)
                if hwnd is None:
                    hwnd = find_hwnd_for_pid(proc.pid, "Iris")
                if core_ready_ms is not None and hwnd is not None and len(tree["webview2"]) >= 3:
                    break
                time.sleep(0.1)
            ui_ready_ms = round((time.perf_counter() - t0) * 1000.0, 1)
            time.sleep(3.0)

            open_tree = _snapshot_desktop_tree(proc.pid, wv_dir)
            open_pids = [p["pid"] for g in open_tree.values() for p in g]
            open_metrics = measure_pids_window(open_pids, idle_s)
            open_metrics["iris_count"] = len(open_tree["iris"])
            open_metrics["core_count"] = len(open_tree["core"])
            open_metrics["webview2_count"] = len(open_tree["webview2"])
            open_metrics["by_role"] = {
                role: round(sum((sample_pid(p["pid"]) or {}).get("private_bytes_mb", 0.0) for p in plist), 2)
                for role, plist in open_tree.items()
            }

            # Close main window to tray
            WM_CLOSE = 0x0010
            if hwnd:
                _user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)
            time.sleep(8.0)

            tray_tree = _snapshot_desktop_tree(proc.pid, wv_dir)
            tray_pids = [p["pid"] for g in tray_tree.values() for p in g]
            tray_metrics = measure_pids_window(tray_pids, min(idle_s, 10.0))
            tray_metrics["iris_count"] = len(tray_tree["iris"])
            tray_metrics["core_count"] = len(tray_tree["core"])
            tray_metrics["webview2_count"] = len(tray_tree["webview2"])
            tray_metrics["by_role"] = {
                role: round(sum((sample_pid(p["pid"]) or {}).get("private_bytes_mb", 0.0) for p in plist), 2)
                for role, plist in tray_tree.items()
            }

            # Reopen main window via single-instance launch
            t_reopen = time.perf_counter()
            subprocess.Popen([str(iris_exe)], cwd=str(app_dir), env=env)
            reopen_hwnd = None
            while time.perf_counter() - t_reopen < 15.0:
                reopen_hwnd = find_hwnd_for_pid(proc.pid, "Iris")
                if reopen_hwnd:
                    break
                time.sleep(0.05)
            reopen_ms = round((time.perf_counter() - t_reopen) * 1000.0, 1) if reopen_hwnd else None
            time.sleep(2.0)
            reopen_tree = _snapshot_desktop_tree(proc.pid, wv_dir)

            return {
                "avatar_engine": avatar_engine,
                "core_spawn_ms": core_ready_ms,
                "ui_ready_ms": ui_ready_ms,
                "open_idle": open_metrics,
                "tray_idle": tray_metrics,
                "reopen_ms": reopen_ms,
                "reopen_webview2_count": len(reopen_tree["webview2"]),
            }
        finally:
            # Attempt clean termination of Iris + its children
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
            time.sleep(1.5)
            leftover = _snapshot_desktop_tree(proc.pid, wv_dir)
            for group in leftover.values():
                for p in group:
                    try:
                        subprocess.run(["taskkill", "/F", "/PID", str(p["pid"])], capture_output=True, timeout=5)
                    except Exception:
                        pass


# ---------------------------------------------------------------------------
# Scenario C: IrisTiny / Bloom desktop mode
# ---------------------------------------------------------------------------

def profile_tiny(app_dir: Path, idle_s: float) -> dict:
    tiny_exe = app_dir / "IrisTiny.exe"
    with tempfile.TemporaryDirectory(prefix="iris-prof-tiny-") as tmp:
        cfg_dir = Path(tmp) / "IrisTiny"
        cfg_dir.mkdir(parents=True, exist_ok=True)
        (cfg_dir / "settings.json").write_text(
            json.dumps(
                {
                    "bloom_desktop": True,
                    "bloom_voice": False,
                    "bloom_music": False,
                    "bloom_autonomy": "calm",
                }
            ),
            encoding="utf-8",
        )
        env = isolated_env(tmp, IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-prof-tiny-" + uuid.uuid4().hex)
        proc = subprocess.Popen([str(tiny_exe), "--avatar-host"], cwd=str(app_dir), env=env)
        try:
            time.sleep(3.0)
            metrics = measure_pids_window([proc.pid], idle_s)
            procs = list_processes_by_name_and_cmd({"IrisTiny.exe"})
            metrics["threads"] = next((p["threads"] for p in procs if p["pid"] == proc.pid), None)
            return metrics
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()


# ---------------------------------------------------------------------------
# Scenario D: Voice & Semantic Models (direct iris-model.exe IPC)
# ---------------------------------------------------------------------------

def _read_wav_pcm16(path: Path) -> bytes:
    data = path.read_bytes()
    idx = data.find(b"data")
    if idx < 0:
        raise ValueError(f"No data chunk in {path}")
    size = struct.unpack_from("<I", data, idx + 4)[0]
    return data[idx + 8 : idx + 8 + size]


def _send_frame(proc: subprocess.Popen, header: dict, payload: bytes = b"") -> None:
    assert proc.stdin is not None
    raw = json.dumps(header, ensure_ascii=False).encode("utf-8")
    proc.stdin.write(struct.pack("<II", len(raw), len(payload)))
    proc.stdin.write(raw)
    if payload:
        proc.stdin.write(payload)
    proc.stdin.flush()


def _recv_frame(proc: subprocess.Popen) -> tuple[dict, bytes]:
    assert proc.stdout is not None
    hdr = proc.stdout.read(8)
    if len(hdr) != 8:
        raise EOFError("iris-model closed stdout unexpectedly")
    h, b = struct.unpack("<II", hdr)
    meta = json.loads(proc.stdout.read(h).decode("utf-8"))
    data = proc.stdout.read(b) if b else b""
    return meta, data


def _pcm16_rms(pcm: bytes) -> float:
    n = len(pcm) // 2
    if n == 0:
        return 0.0
    acc = 0.0
    for (s,) in struct.iter_unpack("<h", pcm[: n * 2]):
        x = s / 32768.0
        acc += x * x
    return math.sqrt(acc / n)


def _start_worker(app_dir: Path, kind: str, models_dir: Path, threads: int, device: str, ort_dll: str | None):
    worker = app_dir / "core" / "iris-model.exe"
    env = isolated_env(str(models_dir.parent))
    if kind == "stt":
        env["IRIS_STT_DEVICE"] = device
        env["VOICE_STT_DEVICE"] = device
    elif kind == "tts":
        env["IRIS_TTS_DEVICE"] = device
        env["VOICE_TTS_DEVICE"] = device
    elif kind == "e5":
        env["IRIS_E5_DEVICE"] = device
    if ort_dll:
        env["ORT_GPU_DYLIB_PATH"] = ort_dll
        env["ORT_DYLIB_PATH"] = ort_dll if device != "cpu" else str(app_dir / "core" / "onnxruntime.dll")
    return subprocess.Popen(
        [str(worker), kind, str(models_dir), str(threads)],
        cwd=str(worker.parent),
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )


def profile_models(app_dir: Path, models_dir: Path, device: str, ort_dll: str | None, threads: int) -> dict:
    results: dict[str, dict] = {"device_requested": device, "ort_dll": ort_dll, "threads": threads}
    vram_base = gpu_vram_used_mb()
    results["vram_baseline_mb"] = vram_base

    # 1. Silero VAD (100 frames of 512 samples)
    try:
        t0 = time.perf_counter()
        proc = _start_worker(app_dir, "vad", models_dir, 1, "cpu", None)
        try:
            _send_frame(proc, {"id": 1, "op": "load"})
            _recv_frame(proc)
            load_ms = round((time.perf_counter() - t0) * 1000.0, 1)
            frame = bytes(1024)
            t1 = time.perf_counter()
            for i in range(100):
                _send_frame(proc, {"id": i + 2, "reset": i == 0}, frame)
                m, _ = _recv_frame(proc)
                if "error" in m:
                    raise RuntimeError(m["error"])
            infer_100_ms = round((time.perf_counter() - t1) * 1000.0, 1)
            mem = sample_pid(proc.pid) or {}
            results["vad"] = {
                "load_ms": load_ms,
                "infer_100_frames_ms": infer_100_ms,
                "per_frame_ms": round(infer_100_ms / 100.0, 2),
                "private_bytes_mb": mem.get("private_bytes_mb"),
                "working_set_mb": mem.get("working_set_mb"),
            }
        finally:
            proc.kill()
            proc.wait(timeout=5)
    except Exception as exc:
        results["vad"] = {"error": str(exc)}

    # 2. Smart Turn v3.2
    q_wav = ROOT / "tests/fixtures/live_audio/complete_question_ru.wav"
    q_pcm = _read_wav_pcm16(q_wav)
    p_wav = ROOT / "tests/fixtures/live_audio/short_pause_continuation_ru.wav"
    p_pcm = _read_wav_pcm16(p_wav)
    try:
        t0 = time.perf_counter()
        proc = _start_worker(app_dir, "turn", models_dir, 2, "cpu", None)
        try:
            _send_frame(proc, {"id": 1, "op": "load"})
            _recv_frame(proc)
            load_ms = round((time.perf_counter() - t0) * 1000.0, 1)
            t1 = time.perf_counter()
            _send_frame(proc, {"id": 2}, q_pcm)
            m1, _ = _recv_frame(proc)
            cold_ms = round((time.perf_counter() - t1) * 1000.0, 1)
            t2 = time.perf_counter()
            _send_frame(proc, {"id": 3}, q_pcm)
            m2, _ = _recv_frame(proc)
            warm_ms = round((time.perf_counter() - t2) * 1000.0, 1)
            mem = sample_pid(proc.pid) or {}
            results["turn"] = {
                "load_ms": load_ms,
                "cold_infer_ms": cold_ms,
                "warm_infer_ms": warm_ms,
                "probability": m2.get("probability"),
                "complete": m2.get("complete"),
                "private_bytes_mb": mem.get("private_bytes_mb"),
                "working_set_mb": mem.get("working_set_mb"),
            }
        finally:
            proc.kill()
            proc.wait(timeout=5)
    except Exception as exc:
        results["turn"] = {"error": str(exc)}

    # 3. GigaAM v3 RNNT STT
    try:
        t0 = time.perf_counter()
        proc = _start_worker(app_dir, "stt", models_dir, threads, device, ort_dll)
        try:
            _send_frame(proc, {"id": 1, "op": "load"})
            _recv_frame(proc)
            load_ms = round((time.perf_counter() - t0) * 1000.0, 1)
            t1 = time.perf_counter()
            _send_frame(proc, {"id": 2}, q_pcm)
            m1, _ = _recv_frame(proc)
            infer1_ms = round((time.perf_counter() - t1) * 1000.0, 1)
            t2 = time.perf_counter()
            _send_frame(proc, {"id": 3}, p_pcm)
            m2, _ = _recv_frame(proc)
            infer2_ms = round((time.perf_counter() - t2) * 1000.0, 1)
            # Repeat question for warm measurement
            t3 = time.perf_counter()
            _send_frame(proc, {"id": 4}, q_pcm)
            m3, _ = _recv_frame(proc)
            infer3_ms = round((time.perf_counter() - t3) * 1000.0, 1)
            mem = sample_pid(proc.pid) or {}
            vram_peak = gpu_vram_used_mb()
            dur_q = len(q_pcm) / 32000.0
            dur_p = len(p_pcm) / 32000.0
            results["stt"] = {
                "load_ms": load_ms,
                "cuda_active": m3.get("cuda"),
                "device_active": m3.get("device"),
                "fallback_reason": m3.get("fallback_reason"),
                "q_audio_s": round(dur_q, 2),
                "q_cold_ms": infer1_ms,
                "q_warm_ms": infer3_ms,
                "q_rtf": round((infer3_ms / 1000.0) / max(dur_q, 1e-3), 3),
                "q_text": m3.get("text"),
                "p_audio_s": round(dur_p, 2),
                "p_ms": infer2_ms,
                "p_text": m2.get("text"),
                "private_bytes_mb": mem.get("private_bytes_mb"),
                "working_set_mb": mem.get("working_set_mb"),
                "vram_delta_mb": round(vram_peak - vram_base, 1) if (vram_peak is not None and vram_base is not None) else None,
            }
        finally:
            proc.kill()
            proc.wait(timeout=5)
    except Exception as exc:
        results["stt"] = {"error": str(exc)}

    # 4. RUAccent + TeraTTSv2
    short_text = "Привет, как твои дела?"
    med_text = "Я проверила все настройки и готова продолжить работу. Если захочешь что-то изменить, просто скажи мне."
    try:
        t0 = time.perf_counter()
        acc = _start_worker(app_dir, "accent", models_dir, 1, "cpu", None)
        try:
            _send_frame(acc, {"id": 1, "op": "load"})
            _recv_frame(acc)
            acc_load_ms = round((time.perf_counter() - t0) * 1000.0, 1)
            t1 = time.perf_counter()
            _send_frame(acc, {"id": 2, "text": short_text})
            ms, _ = _recv_frame(acc)
            short_prep_ms = round((time.perf_counter() - t1) * 1000.0, 1)
            t2 = time.perf_counter()
            _send_frame(acc, {"id": 3, "text": med_text})
            mm, _ = _recv_frame(acc)
            med_prep_ms = round((time.perf_counter() - t2) * 1000.0, 1)
            short_model_text = ms.get("model_text", "")
            med_model_text = mm.get("model_text", "")
            results["accent"] = {
                "load_ms": acc_load_ms,
                "short_ms": short_prep_ms,
                "med_ms": med_prep_ms,
                "short_model_text": short_model_text,
            }
        finally:
            acc.kill()
            acc.wait(timeout=5)

        t0 = time.perf_counter()
        tts = _start_worker(app_dir, "tts", models_dir, threads, device, ort_dll)
        try:
            _send_frame(tts, {"id": 1, "op": "load"})
            _recv_frame(tts)
            tts_load_ms = round((time.perf_counter() - t0) * 1000.0, 1)

            def synth(req_id: int, model_text: str, stream: bool = True):
                ts = time.perf_counter()
                _send_frame(
                    tts,
                    {
                        "id": req_id,
                        "model_text": model_text,
                        "voice": "ru_f1",
                        "style": "auto",
                        "expression": "natural",
                        "tempo": 1.0,
                        "stream": stream,
                        "chunk_frames": 8,
                    },
                )
                first_ms = None
                pcm_all = bytearray()
                last_meta = {}
                while True:
                    m, data = _recv_frame(tts)
                    if "error" in m:
                        raise RuntimeError(m["error"])
                    if data and first_ms is None:
                        first_ms = round((time.perf_counter() - ts) * 1000.0, 1)
                    pcm_all.extend(data)
                    last_meta = m
                    if not m.get("more"):
                        break
                total_ms = round((time.perf_counter() - ts) * 1000.0, 1)
                sr = int(last_meta.get("sample_rate", 44100))
                audio_s = len(pcm_all) / (2.0 * sr)
                return {
                    "first_audio_ms": first_ms,
                    "total_ms": total_ms,
                    "audio_s": round(audio_s, 2),
                    "rtf": round((total_ms / 1000.0) / max(audio_s, 1e-3), 3),
                    "rms": round(_pcm16_rms(bytes(pcm_all)), 4),
                    "device_active": last_meta.get("device"),
                    "fallback_reason": last_meta.get("fallback_reason"),
                }

            short_cold = synth(2, short_model_text, stream=True)
            short_warm = synth(3, short_model_text, stream=True)
            med_warm = synth(4, med_model_text, stream=True)
            mem = sample_pid(tts.pid) or {}
            vram_peak = gpu_vram_used_mb()
            results["tts"] = {
                "load_ms": tts_load_ms,
                "short_cold": short_cold,
                "short_warm": short_warm,
                "medium_warm": med_warm,
                "private_bytes_mb": mem.get("private_bytes_mb"),
                "working_set_mb": mem.get("working_set_mb"),
                "vram_delta_mb": round(vram_peak - vram_base, 1) if (vram_peak is not None and vram_base is not None) else None,
            }
        finally:
            tts.kill()
            tts.wait(timeout=5)
    except Exception as exc:
        results["tts"] = {"error": str(exc)}

    # 5. E5 (optional)
    e5_dir = models_dir / "multilingual-e5-small"
    if (e5_dir / "model.onnx").is_file() and (e5_dir / "tokenizer.json").is_file():
        results["e5"] = {"available": True}
    else:
        results["e5"] = {"available": False, "note": "multilingual-e5-small not present in models dir"}

    return results


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--models-dir", type=Path, default=Path(r"D:\irisss\Iris-models"))
    parser.add_argument("--ort-dll", type=str, default=None)
    parser.add_argument("--device", type=str, default="cpu", choices=("cpu", "directml", "cuda", "auto"))
    parser.add_argument("--threads", type=int, default=4)
    parser.add_argument("--skip-desktop", action="store_true")
    parser.add_argument("--skip-tiny", action="store_true")
    parser.add_argument("--skip-models", action="store_true")
    parser.add_argument("--quick", action="store_true")
    args = parser.parse_args()

    idle_s = 8.0 if args.quick else 20.0
    app_dir = args.app_dir.resolve()
    report: dict = {
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "app_dir": str(app_dir),
        "idle_window_s": idle_s,
    }

    print("[1/4] Profiling iris-core standalone...")
    report["core_standalone"] = profile_core_standalone(app_dir, idle_s)
    print(f"  core startup={report['core_standalone']['startup_to_health_ms']}ms, idle priv={report['core_standalone']['idle']['private_bytes_mb']}MB, cpu={report['core_standalone']['idle']['cpu_one_core_pct']}%")

    if not args.skip_desktop:
        print("[2/4] Profiling Desktop (avatar_engine=none)...")
        report["desktop_none"] = profile_desktop(app_dir, "none", idle_s)
        print(f"  open priv={report['desktop_none']['open_idle']['private_bytes_mb']}MB (wv2={report['desktop_none']['open_idle']['webview2_count']}), tray priv={report['desktop_none']['tray_idle']['private_bytes_mb']}MB (wv2={report['desktop_none']['tray_idle']['webview2_count']})")

    if not args.skip_tiny:
        print("[3/4] Profiling IrisTiny / Bloom...")
        report["tiny_bloom"] = profile_tiny(app_dir, idle_s)
        print(f"  tiny priv={report['tiny_bloom']['private_bytes_mb']}MB, cpu_1core={report['tiny_bloom']['cpu_one_core_pct']}%, cpu_total={report['tiny_bloom']['cpu_total_pct']}%")

    if not args.skip_models and args.models_dir.is_dir():
        print(f"[4/4] Profiling models (device={args.device})...")
        report["models"] = profile_models(app_dir, args.models_dir.resolve(), args.device, args.ort_dll, args.threads)
        print("  models:", json.dumps({k: v for k, v in report["models"].items() if k in ("vad", "turn", "stt", "tts")}, ensure_ascii=False)[:400])

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"Saved profile report to {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
