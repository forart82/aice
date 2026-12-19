"""External build/run adapters and HTTP server lifecycle manager.

Loads `arena_manifest.json` (with convention fallbacks for standard polyglot
toolchains), builds compiled artifacts under strict timeout and process-group
isolation, executes CLI invocations, and manages ephemeral-port HTTP servers
with guaranteed process-group teardown.
"""

from __future__ import annotations

import json
import os
import re
import signal
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import IO, Sequence

MANIFEST_FILENAME = "arena_manifest.json"

MANIFEST_SCHEMA_HELP = (
    'Expected arena_manifest.json schema: '
    '{"spec": "<spec_id>", "target": "<target_id>", "kind": "cli|http", '
    '"build_cmd": ["..."] (or []), "run_cmd": ["..."] (non-empty list of strings), '
    '"health_path": "/api/health" (optional for cli)}.'
)

_SHELL_BINS = frozenset({"sh", "/bin/sh", "bash", "/bin/bash", "dash", "/bin/dash", "zsh"})
_PORT_VAR_RE = re.compile(r"\$\{PORT\}|\$PORT\b")
_DATA_DIR_VAR_RE = re.compile(r"\$\{DATA_DIR\}|\$DATA_DIR\b")
_CARGO_SECTION_RE = re.compile(r"^\s*\[{1,2}\s*([^\[\]]+?)\s*\]{1,2}\s*$")
_CARGO_NAME_RE = re.compile(r'^\s*name\s*=\s*"([^"]+)"\s*$')


class ManifestError(RuntimeError):
    """Raised when arena_manifest.json is invalid or no build/run convention applies."""


class ServerStartError(RuntimeError):
    """Raised when an HTTP server fails to launch or pass health checks in time."""


@dataclass(frozen=True)
class ArenaManifest:
    """Validated external build and execution contract for a generated program."""

    spec: str
    target: str
    kind: str
    build_cmd: tuple[str, ...]
    run_cmd: tuple[str, ...]
    health_path: str = "/api/health"


def _validate_cmd_list(raw: object, field_name: str, *, allow_empty: bool) -> tuple[str, ...]:
    if raw is None and allow_empty:
        return ()
    if not isinstance(raw, list):
        raise ManifestError(
            f"Invalid '{field_name}' in {MANIFEST_FILENAME}: expected a JSON list of strings, "
            f"got {type(raw).__name__}. {MANIFEST_SCHEMA_HELP}"
        )
    if not allow_empty and len(raw) == 0:
        raise ManifestError(
            f"Invalid '{field_name}' in {MANIFEST_FILENAME}: must be a non-empty list of strings. "
            f"{MANIFEST_SCHEMA_HELP}"
        )
    cleaned: list[str] = []
    for idx, item in enumerate(raw):
        if not isinstance(item, str) or not item.strip():
            raise ManifestError(
                f"Invalid '{field_name}[{idx}]' in {MANIFEST_FILENAME}: expected non-empty string. "
                f"{MANIFEST_SCHEMA_HELP}"
            )
        cleaned.append(item)
    return tuple(cleaned)


def _detect_cargo_binary_name(cargo_toml: Path, fallback_name: str) -> str:
    """Extract [[bin]] or [package] name from Cargo.toml (build manifest metadata only)."""
    try:
        lines = cargo_toml.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return fallback_name

    section = ""
    bin_name: str | None = None
    pkg_name: str | None = None
    for line in lines:
        stripped = line.split("#", 1)[0].strip()
        if not stripped:
            continue
        sec_m = _CARGO_SECTION_RE.match(stripped)
        if sec_m:
            section = sec_m.group(1).strip()
            continue
        name_m = _CARGO_NAME_RE.match(stripped)
        if name_m:
            if section == "[bin]" or section == "bin":
                if bin_name is None:
                    bin_name = name_m.group(1).strip()
            elif section == "package" and pkg_name is None:
                pkg_name = name_m.group(1).strip()
    return bin_name or pkg_name or fallback_name


def _detect_makefile_build_cmd(makefile: Path) -> tuple[str, ...]:
    """Use `make build` if Makefile declares a `build:` target, otherwise `make`."""
    try:
        content = makefile.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ("make", "build")
    if re.search(r"(?m)^build\s*:", content):
        return ("make", "build")
    return ("make",)


def _fallback_manifest(program_dir: Path, target_id: str, spec_id: str) -> ArenaManifest:
    """Infer build_cmd and run_cmd from standard project conventions when manifest is absent."""
    kind = "http" if spec_id == "issue_portal" else "cli"

    # 1. Rust (Cargo.toml)
    cargo_toml = program_dir / "Cargo.toml"
    if cargo_toml.is_file():
        bin_name = _detect_cargo_binary_name(cargo_toml, program_dir.name)
        return ArenaManifest(
            spec=spec_id,
            target=target_id,
            kind=kind,
            build_cmd=("cargo", "build", "--release"),
            run_cmd=(f"./target/release/{bin_name}",),
        )

    # 2. Makefile (C / C++ / Make-driven builds)
    for mk_name in ("Makefile", "makefile"):
        makefile = program_dir / mk_name
        if makefile.is_file():
            run_bin = "./bin/app"
            if not (program_dir / "bin" / "app").exists() and (program_dir / "app").is_file():
                run_bin = "./app"
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=_detect_makefile_build_cmd(makefile),
                run_cmd=(run_bin,),
            )

    # 3. Go (go.mod)
    if (program_dir / "go.mod").is_file():
        return ArenaManifest(
            spec=spec_id,
            target=target_id,
            kind=kind,
            build_cmd=("go", "build", "-o", "./bin/app", "."),
            run_cmd=("./bin/app",),
        )

    # 4. C# / .NET (*.csproj)
    csprojs = sorted(program_dir.glob("*.csproj"))
    if csprojs:
        return ArenaManifest(
            spec=spec_id,
            target=target_id,
            kind=kind,
            build_cmd=("dotnet", "build", "-c", "Release"),
            run_cmd=("dotnet", "run", "--no-build", "-c", "Release", "--"),
        )

    # 5. Java (Main.java or src/Main.java)
    for rel_java in ("Main.java", "src/Main.java"):
        if (program_dir / rel_java).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=("javac", "-d", "build", rel_java),
                run_cmd=("java", "-cp", "build", "Main"),
            )

    # 6. Kotlin (Main.kt or src/Main.kt)
    for rel_kt in ("Main.kt", "src/Main.kt"):
        if (program_dir / rel_kt).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=("kotlinc", rel_kt, "-include-runtime", "-d", "app.jar"),
                run_cmd=("java", "-jar", "app.jar"),
            )

    # 7. TypeScript / TSX (Bun)
    for rel_ts in ("index.ts", "server.tsx", "main.ts", "src/index.ts", "src/server.tsx", "src/main.ts"):
        if (program_dir / rel_ts).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=(),
                run_cmd=("bun", "run", rel_ts),
            )

    # 8. Python
    for rel_py in ("main.py", "app.py", "server.py", "src/main.py", "src/app.py"):
        if (program_dir / rel_py).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=(),
                run_cmd=("python3", rel_py),
            )

    # 9. PHP (HTTP web root or CLI script)
    if (program_dir / "public" / "index.php").is_file():
        return ArenaManifest(
            spec=spec_id,
            target=target_id,
            kind=kind,
            build_cmd=(),
            run_cmd=("php", "-S", "127.0.0.1:${PORT}", "-t", "public", "public/index.php"),
        )
    for rel_php in ("main.php", "app.php", "cli.php", "index.php", "src/main.php"):
        if (program_dir / rel_php).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=(),
                run_cmd=("php", rel_php),
            )

    # 10. Bash
    for rel_sh in ("main.sh", "cli.sh", "app.sh", "bin/app.sh"):
        if (program_dir / rel_sh).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=(),
                run_cmd=("bash", rel_sh),
            )

    # 11. Ruby
    for rel_rb in ("main.rb", "app.rb", "bin/app.rb"):
        if (program_dir / rel_rb).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=(),
                run_cmd=("ruby", rel_rb),
            )

    # 12. Dart
    for rel_dart in ("bin/main.dart", "main.dart"):
        if (program_dir / rel_dart).is_file():
            return ArenaManifest(
                spec=spec_id,
                target=target_id,
                kind=kind,
                build_cmd=(),
                run_cmd=("dart", "run", rel_dart),
            )

    raise ManifestError(
        f"Missing {MANIFEST_FILENAME} in {program_dir} and no convention entrypoint found "
        f"(checked Cargo.toml, Makefile, go.mod, *.csproj, Main.java, Main.kt, index.ts/server.tsx, "
        f"main.py/app.py, public/index.php, main.php, main.sh, main.rb, main.dart). "
        f"{MANIFEST_SCHEMA_HELP}"
    )


def load_manifest(program_dir: Path, target_id: str, spec_id: str) -> ArenaManifest:
    """Load and validate `<program_dir>/arena_manifest.json`, with convention fallbacks."""
    root = Path(program_dir)
    if not root.is_dir():
        raise ManifestError(f"Program directory does not exist: {root}. {MANIFEST_SCHEMA_HELP}")

    manifest_path = root / MANIFEST_FILENAME
    if not manifest_path.is_file():
        return _fallback_manifest(root, target_id, spec_id)

    try:
        raw_text = manifest_path.read_text(encoding="utf-8")
        data = json.loads(raw_text)
    except (OSError, json.JSONDecodeError) as exc:
        raise ManifestError(
            f"Failed to parse {manifest_path}: {exc}. {MANIFEST_SCHEMA_HELP}"
        ) from exc

    if not isinstance(data, dict):
        raise ManifestError(
            f"Invalid {manifest_path}: top-level JSON value must be an object. "
            f"{MANIFEST_SCHEMA_HELP}"
        )

    spec_val = data.get("spec")
    if spec_val is None or spec_val == "":
        spec_val = spec_id
    elif not isinstance(spec_val, str):
        raise ManifestError(f"Invalid 'spec' in {manifest_path}: expected string. {MANIFEST_SCHEMA_HELP}")

    target_val = data.get("target")
    if target_val is None or target_val == "":
        target_val = target_id
    elif not isinstance(target_val, str):
        raise ManifestError(f"Invalid 'target' in {manifest_path}: expected string. {MANIFEST_SCHEMA_HELP}")

    default_kind = "http" if spec_id == "issue_portal" else "cli"
    kind_val = data.get("kind")
    if kind_val is None or kind_val == "":
        kind_val = default_kind
    elif not isinstance(kind_val, str):
        raise ManifestError(f"Invalid 'kind' in {manifest_path}: expected string. {MANIFEST_SCHEMA_HELP}")

    build_cmd = _validate_cmd_list(data.get("build_cmd", []), "build_cmd", allow_empty=True)
    run_cmd = _validate_cmd_list(data.get("run_cmd"), "run_cmd", allow_empty=False)

    health_raw = data.get("health_path")
    if health_raw is None or health_raw == "":
        health_path = "/api/health"
    elif isinstance(health_raw, str):
        health_path = health_raw if health_raw.startswith("/") else "/" + health_raw
    else:
        raise ManifestError(
            f"Invalid 'health_path' in {manifest_path}: expected string or null. {MANIFEST_SCHEMA_HELP}"
        )

    return ArenaManifest(
        spec=spec_val,
        target=target_val,
        kind=kind_val,
        build_cmd=build_cmd,
        run_cmd=run_cmd,
        health_path=health_path,
    )


def _resolve_cmd(program_dir: Path, cmd: Sequence[str]) -> list[str]:
    """Resolve local relative executable paths (e.g. `./bin/app`) against `program_dir`."""
    resolved = list(cmd)
    if not resolved:
        return resolved
    exe = resolved[0]
    if "/" in exe and not os.path.isabs(exe):
        candidate = (program_dir / exe).resolve()
        if candidate.exists():
            resolved[0] = str(candidate)
    return resolved


def _kill_process_group(proc: subprocess.Popen[object], *, grace_s: float = 2.0) -> None:
    """Safely terminate an isolated process group (`SIGTERM` then `SIGKILL`)."""
    own_pgid = os.getpgrp()
    try:
        pgid = os.getpgid(proc.pid)
    except (ProcessLookupError, PermissionError, OSError):
        pgid = proc.pid

    if pgid != own_pgid:
        try:
            os.killpg(pgid, signal.SIGTERM)
        except (ProcessLookupError, PermissionError, OSError):
            pass
    else:
        try:
            proc.terminate()
        except OSError:
            pass

    if grace_s > 0:
        try:
            proc.wait(timeout=grace_s)
            return
        except subprocess.TimeoutExpired:
            pass

    if pgid != own_pgid:
        try:
            os.killpg(pgid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError, OSError):
            pass
    else:
        try:
            proc.kill()
        except OSError:
            pass

    try:
        proc.wait(timeout=3.0)
    except subprocess.TimeoutExpired:
        pass


def _combine_output_snippet(stdout: str, stderr: str, max_chars: int = 4000) -> str:
    parts: list[str] = []
    if stderr.strip():
        parts.append(stderr.strip())
    if stdout.strip():
        parts.append(stdout.strip())
    combined = "\n".join(parts)
    if len(combined) <= max_chars:
        return combined
    return "... [truncated] ...\n" + combined[-(max_chars - 20) :]


def build_program(
    program_dir: Path,
    manifest: ArenaManifest,
    timeout_s: int = 120,
) -> tuple[bool, str, float]:
    """Run `manifest.build_cmd` in `program_dir` with timeout & clean stderr capture."""
    if not manifest.build_cmd:
        return (True, "", 0.0)

    root = Path(program_dir)
    cmd = _resolve_cmd(root, manifest.build_cmd)
    t0 = time.monotonic()
    try:
        proc = subprocess.Popen(
            cmd,
            cwd=root,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            start_new_session=True,
        )
    except OSError as exc:
        wall_ms = (time.monotonic() - t0) * 1000.0
        return (False, f"Failed to execute build_cmd {cmd!r}: {exc}", wall_ms)

    try:
        stdout, stderr = proc.communicate(timeout=timeout_s)
    except subprocess.TimeoutExpired:
        _kill_process_group(proc, grace_s=0.5)
        try:
            stdout, stderr = proc.communicate(timeout=2.0)
        except Exception:
            stdout, stderr = "", ""
        wall_ms = (time.monotonic() - t0) * 1000.0
        snippet = _combine_output_snippet(stdout or "", stderr or "")
        msg = f"Build timed out after {timeout_s}s ({cmd!r})."
        if snippet:
            msg = f"{msg}\n{snippet}"
        return (False, msg, wall_ms)

    wall_ms = (time.monotonic() - t0) * 1000.0
    if proc.returncode == 0:
        return (True, _combine_output_snippet("", stderr or "", max_chars=2000), wall_ms)
    snippet = _combine_output_snippet(stdout or "", stderr or "", max_chars=4000)
    if not snippet:
        snippet = f"Build command {cmd!r} exited with code {proc.returncode}."
    return (False, snippet, wall_ms)


def run_cli_cmd(
    program_dir: Path,
    run_cmd: list[str] | tuple[str, ...],
    args: list[str],
    *,
    stdin_text: str | None = None,
    timeout_s: float = 15.0,
    env_extra: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    """Execute a CLI command against the built/interpreted program with strict timeout."""
    root = Path(program_dir)
    cmd = _resolve_cmd(root, run_cmd) + list(args)
    env = os.environ.copy()
    if env_extra:
        env.update({str(k): str(v) for k, v in env_extra.items()})

    try:
        proc = subprocess.Popen(
            cmd,
            cwd=root,
            stdin=subprocess.PIPE if stdin_text is not None else subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            env=env,
            start_new_session=True,
        )
    except OSError as exc:
        return subprocess.CompletedProcess(
            args=cmd,
            returncode=127,
            stdout="",
            stderr=f"Failed to launch command {cmd!r}: {exc}",
        )

    try:
        stdout, stderr = proc.communicate(input=stdin_text, timeout=timeout_s)
        return subprocess.CompletedProcess(
            args=cmd,
            returncode=proc.returncode,
            stdout=stdout or "",
            stderr=stderr or "",
        )
    except subprocess.TimeoutExpired:
        _kill_process_group(proc, grace_s=0.5)
        try:
            stdout, stderr = proc.communicate(timeout=2.0)
        except Exception:
            stdout, stderr = "", ""
        timeout_note = f"\n[oracle] command timed out after {timeout_s}s: {cmd!r}"
        return subprocess.CompletedProcess(
            args=cmd,
            returncode=124,
            stdout=stdout or "",
            stderr=(stderr or "") + timeout_note,
        )


def _allocate_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _expand_server_cmd(cmd: Sequence[str], *, port: int, data_dir: Path) -> list[str]:
    """Expand ${PORT}/$PORT and ${DATA_DIR}/$DATA_DIR placeholders for direct-exec commands."""
    expanded = list(cmd)
    if not expanded:
        return expanded
    # If invoking a shell directly (`sh -c ...`), let the shell expand env vars natively.
    if os.path.basename(expanded[0]) in _SHELL_BINS or expanded[0] in _SHELL_BINS:
        return expanded
    port_s = str(port)
    data_s = str(data_dir)
    out: list[str] = []
    for token in expanded:
        tok = _PORT_VAR_RE.sub(port_s, token)
        tok = _DATA_DIR_VAR_RE.sub(data_s, tok)
        out.append(tok)
    return out


class RunningServer:
    """Context manager controlling a locally bound HTTP server process group."""

    def __init__(
        self,
        *,
        process: subprocess.Popen[bytes],
        port: int,
        base_url: str,
        stderr_file: IO[bytes],
        stdout_file: IO[bytes],
    ) -> None:
        self.process = process
        self.port = port
        self.base_url = base_url
        self._stderr_file = stderr_file
        self._stdout_file = stdout_file
        self._stopped = False

    def stderr_tail(self, max_chars: int = 2000) -> str:
        """Read the latest stderr (and stdout fallback) bytes emitted by the server."""
        chunks: list[str] = []
        for label, fh in (("stderr", self._stderr_file), ("stdout", self._stdout_file)):
            try:
                if fh.closed:
                    continue
                fh.flush()
                fh.seek(0, os.SEEK_END)
                size = fh.tell()
                read_len = min(size, max_chars * 2)
                fh.seek(max(0, size - read_len))
                raw = fh.read()
                text = raw.decode("utf-8", errors="replace").strip()
                if text:
                    chunks.append(f"[{label}]\n{text}")
            except OSError:
                continue
        combined = "\n".join(chunks)
        if len(combined) <= max_chars:
            return combined
        return "... [truncated] ...\n" + combined[-(max_chars - 20) :]

    def stop(self) -> None:
        """Terminate the server's process group cleanly (`SIGTERM` then `SIGKILL`)."""
        if self._stopped:
            return
        self._stopped = True
        try:
            if self.process.poll() is None:
                _kill_process_group(self.process, grace_s=3.0)
            else:
                try:
                    self.process.wait(timeout=1.0)
                except subprocess.TimeoutExpired:
                    pass
        finally:
            for fh in (self._stderr_file, self._stdout_file):
                try:
                    if not fh.closed:
                        fh.close()
                except OSError:
                    pass

    def __enter__(self) -> RunningServer:
        return self

    def __exit__(self, exc_type: object, exc: object, tb: object) -> None:
        self.stop()


def start_http_server(
    program_dir: Path,
    manifest: ArenaManifest,
    data_dir: Path,
    *,
    env_extra: dict[str, str] | None = None,
    startup_timeout_s: float = 15.0,
) -> RunningServer:
    """Launch `manifest.run_cmd` on a free localhost port and poll its health endpoint."""
    root = Path(program_dir)
    data_path = Path(data_dir)
    data_path.mkdir(parents=True, exist_ok=True)

    port = _allocate_free_port()
    base_url = f"http://127.0.0.1:{port}"
    health_path = manifest.health_path or "/api/health"
    if not health_path.startswith("/"):
        health_path = "/" + health_path
    health_url = f"{base_url}{health_path}"

    cmd = _resolve_cmd(root, _expand_server_cmd(manifest.run_cmd, port=port, data_dir=data_path))

    env = os.environ.copy()
    env["PORT"] = str(port)
    env["HOST"] = "127.0.0.1"
    env["DATA_DIR"] = str(data_path)
    if env_extra:
        env.update({str(k): str(v) for k, v in env_extra.items()})

    stdout_fh = tempfile.TemporaryFile(mode="w+b")
    stderr_fh = tempfile.TemporaryFile(mode="w+b")

    try:
        proc = subprocess.Popen(
            cmd,
            cwd=root,
            stdin=subprocess.DEVNULL,
            stdout=stdout_fh,
            stderr=stderr_fh,
            env=env,
            start_new_session=True,
        )
    except OSError as exc:
        stdout_fh.close()
        stderr_fh.close()
        raise ServerStartError(f"Failed to launch HTTP server {cmd!r}: {exc}") from exc

    server = RunningServer(
        process=proc,
        port=port,
        base_url=base_url,
        stderr_file=stderr_fh,
        stdout_file=stdout_fh,
    )

    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    deadline = time.monotonic() + float(startup_timeout_s)
    last_err = "server not yet responding"

    while time.monotonic() < deadline:
        rc = proc.poll()
        if rc is not None:
            tail = server.stderr_tail()
            server.stop()
            raise ServerStartError(
                f"HTTP server exited early (rc={rc}) before {health_url} returned 200.\n{tail}"
            )

        try:
            req = urllib.request.Request(health_url, method="GET")
            with opener.open(req, timeout=1.0) as resp:
                if resp.status == 200:
                    return server
                last_err = f"HTTP {resp.status}"
        except urllib.error.HTTPError as exc:
            last_err = f"HTTP {exc.code}"
        except Exception as exc:  # noqa: BLE001 — connection refused / reset while booting
            last_err = str(exc)

        time.sleep(0.08)

    tail = server.stderr_tail()
    server.stop()
    raise ServerStartError(
        f"HTTP server did not become healthy at {health_url} within {startup_timeout_s}s "
        f"(last error: {last_err}).\n{tail}"
    )
