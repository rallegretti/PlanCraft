"""PlanCraft Status: a small web page beside PlanCraft Server.

Reads the server's folders read-only (plans, and the private config folder for users, the
server's status file and its log). Writes only to its own library folder.

Everyone with a PlanCraft account can sign in, look, and change their own password. Editors and
admins can add new plans to the server's folder (never replacing one). Admins can
also upload and delete library files, read the server log, and manage accounts. Account changes
run PlanCraft's own `plancraft-server user ...` commands, so hashing and file locking stay
PlanCraft's; this page never writes users.json itself. Every account change asks for the
signed-in person's password again and is written to status-audit.log.
"""

from __future__ import annotations

import json
import os
import re
import secrets
import shutil
import socket
import subprocess
import tempfile
import threading
import time
from datetime import datetime
from pathlib import Path

from argon2 import PasswordHasher
from argon2.exceptions import Argon2Error, InvalidHashError
from fastapi import FastAPI, Form, HTTPException, Request, UploadFile
from fastapi.responses import FileResponse, HTMLResponse, RedirectResponse
from fastapi.staticfiles import StaticFiles
from fastapi.templating import Jinja2Templates
from starlette.middleware.sessions import SessionMiddleware

PLANS = Path(os.environ.get("PLANS_DIR", "/plans"))
CONFIG = Path(os.environ.get("CONFIG_DIR", "/config"))
LIBRARY = Path(os.environ.get("LIBRARY_DIR", "/library"))
SERVER_HOST = os.environ.get("PLANCRAFT_HOST", "plancraft")
SERVER_PORT = int(os.environ.get("PLANCRAFT_PORT", "47340"))
# The container's default first password. Anyone signed in with it must change it first.
DEFAULT_PASSWORD = os.environ.get("PLANCRAFT_DEFAULT_PASSWORD", "plancraft")
PLANCRAFT_BIN = os.environ.get("PLANCRAFT_BIN", "plancraft-server")
COOKIE_SECURE = os.environ.get("COOKIE_SECURE", "1") != "0"
MAX_UPLOAD_MB = int(os.environ.get("MAX_UPLOAD_MB", "50"))
ALLOWED_EXT = {
    ".xlsx", ".xlsm", ".xls", ".csv", ".tsv", ".ods",   # spreadsheets
    ".xml", ".mpp", ".plancraft",                       # schedules
    ".pdf", ".docx", ".txt", ".md", ".json",            # reference
}
USER_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$")
ROLES = ("viewer", "editor", "admin")
MIN_PASSWORD, MAX_PASSWORD = 8, 1024   # PlanCraft's own limits (users.rs)
SAFE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 ._()\-]{0,119}$")
MAX_PLAN_MB = 64                      # PlanCraft's own limit on a plan file (limits.rs)
LOCK_FRESH_SECONDS = 120   # PlanCraft refreshes lock files every 30 s

HERE = Path(__file__).parent
app = FastAPI(docs_url=None, redoc_url=None, openapi_url=None)
# A new key each start: everyone signs in again after a restart, and there is no key file to guard.
app.add_middleware(SessionMiddleware, secret_key=secrets.token_hex(32), same_site="strict",
                   max_age=12 * 3600, session_cookie="plancraft_status", https_only=COOKIE_SECURE)
app.mount("/static", StaticFiles(directory=HERE / "static"), name="static")
templates = Jinja2Templates(directory=HERE / "templates")

hasher = PasswordHasher()
verify_slots = threading.Semaphore(2)          # Argon2 is deliberately slow: at most two at once
failures: dict[str, list[float]] = {}          # ip -> times of failed sign-ins
failures_lock = threading.Lock()
MAX_FAILURES, FAILURE_WINDOW = 5, 600


# ---------- reading the server's files ----------

def read_json(path: Path, limit: int = 1_000_000):
    try:
        if not path.is_file() or path.is_symlink() or path.stat().st_size > limit:
            return None
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def load_users() -> dict[str, dict]:
    data = read_json(CONFIG / "users.json") or {}
    users = {}
    for u in data.get("users", []):
        if isinstance(u, dict) and isinstance(u.get("name"), str):
            users[u["name"]] = u
    return users


def server_up() -> bool:
    try:
        with socket.create_connection((SERVER_HOST, SERVER_PORT), timeout=1.5):
            return True
    except OSError:
        return False


def log_tail(lines: int = 60) -> list[str]:
    path = CONFIG / "server.log"
    try:
        with path.open("rb") as f:
            f.seek(max(0, path.stat().st_size - 64 * 1024))
            text = f.read().decode("utf-8", "replace")
    except OSError:
        return []
    return text.splitlines()[-lines:][::-1]   # newest first


def can_see(user: dict, plan_key: str) -> bool:
    if user.get("role") == "admin":
        return True
    return (user.get("plans") or {}).get(plan_key) != "none"


def plan_role(user: dict, plan_key: str) -> str:
    return (user.get("plans") or {}).get(plan_key) or user.get("role", "viewer")


def list_plans(user: dict) -> list[dict]:
    out = []
    if not PLANS.is_dir():
        return out
    now = time.time()
    # PlanCraft Server shares the folder's own plans, not subfolders.
    for p in sorted(PLANS.glob("*.plancraft"), key=lambda p: p.name.lower()):
        rel = p.relative_to(PLANS)
        if any(part.startswith(".") for part in rel.parts) or p.is_symlink() or not p.is_file():
            continue
        key = rel.as_posix()
        if not can_see(user, key):
            continue
        st = p.stat()
        lock = p.with_name(f".{p.name}.lock")
        try:
            open_now = lock.is_file() and now - lock.stat().st_mtime < LOCK_FRESH_SECONDS
        except OSError:
            open_now = False
        out.append({
            "key": key,
            "size": human_size(st.st_size),
            "saved": stamp(st.st_mtime),
            "open": open_now,
            "role": plan_role(user, key),
        })
    return out


def list_library() -> list[dict]:
    if not LIBRARY.is_dir():
        return []
    files = [p for p in LIBRARY.iterdir() if p.is_file() and not p.is_symlink() and not p.name.startswith(".")]
    return [{"name": p.name, "size": human_size(p.stat().st_size), "saved": stamp(p.stat().st_mtime)}
            for p in sorted(files, key=lambda p: p.name.lower())]


def human_size(n: int) -> str:
    for unit in ("B", "KB", "MB", "GB"):
        if n < 1024 or unit == "GB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024
    return f"{n} B"


def stamp(t: float) -> str:
    return datetime.fromtimestamp(t).strftime("%Y-%m-%d %H:%M")


# ---------- who is signed in ----------

def current_user(request: Request) -> dict | None:
    """The signed-in user, read fresh from users.json so removed users and role changes apply at once."""
    name = request.session.get("user")
    if not name:
        return None
    user = load_users().get(name)
    if user is None or user.get("hash") != request.session.get("hash_check"):
        request.session.clear()   # removed, or password changed: sign in again
        return None
    return user


def require(request: Request, admin: bool = False, allow_default: bool = False) -> dict:
    user = current_user(request)
    if user is None:
        raise HTTPException(status_code=303, headers={"Location": "/login"})
    if request.session.get("must_change") and not allow_default:
        raise HTTPException(status_code=303, headers={"Location": "/first-password"})
    if admin and user.get("role") != "admin":
        raise HTTPException(status_code=403, detail="Admins only")
    return user


def client_ip(request: Request) -> str:
    return request.client.host if request.client else "?"


def too_many_failures(ip: str) -> bool:
    with failures_lock:
        recent = [t for t in failures.get(ip, []) if time.time() - t < FAILURE_WINDOW]
        failures[ip] = recent
        return len(recent) >= MAX_FAILURES


def note_failure(ip: str) -> None:
    with failures_lock:
        failures.setdefault(ip, []).append(time.time())


# ---------- account changes, through PlanCraft's own command ----------

def run_user_cmd(args: list[str], password: str | None = None) -> tuple[bool, str]:
    """Runs `plancraft-server user ARGS --config CONFIG`; returns (ok, what it said)."""
    cmd = [PLANCRAFT_BIN, "user", *args, "--config", str(CONFIG)]
    if password is not None:
        cmd.append("--password-stdin")
    try:
        done = subprocess.run(cmd, input=(password + "\n") if password is not None else "",
                              capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as e:
        return False, f"could not run plancraft-server: {e}"
    said = (done.stdout + done.stderr).strip().replace("plancraft-server: ", "")
    return done.returncode == 0, said


def audit(actor: str, ip: str, what: str) -> None:
    line = f"{datetime.now():%Y-%m-%d %H:%M:%S}  {actor} from {ip}: {what}\n"
    try:
        fd = os.open(CONFIG / "status-audit.log", os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        with os.fdopen(fd, "a", encoding="utf-8") as f:
            f.write(line)
    except OSError:
        pass


def audit_tail(lines: int = 30) -> list[str]:
    try:
        return (CONFIG / "status-audit.log").read_text(encoding="utf-8").splitlines()[-lines:][::-1]
    except OSError:
        return []


def password_ok(user: dict, password: str) -> bool:
    with verify_slots:
        try:
            return hasher.verify(user["hash"], password)
        except (Argon2Error, InvalidHashError, KeyError):
            return False


def confirm(request: Request, me: dict, password: str) -> str | None:
    """Checks the signed-in person's password again. Returns an error, or None when it matches."""
    ip = client_ip(request)
    if too_many_failures(ip):
        return "Too many wrong passwords. Try again in 10 minutes."
    if not password_ok(me, password):
        note_failure(ip)
        audit(me["name"], ip, "account change refused: wrong password")
        return "Your password was wrong, so nothing changed."
    return None


def new_password_problem(pw: str, again: str) -> str | None:
    if pw != again:
        return "The two new passwords differ."
    if not MIN_PASSWORD <= len(pw) <= MAX_PASSWORD:
        return f"A password needs {MIN_PASSWORD} to {MAX_PASSWORD} characters."
    if "\n" in pw or "\r" in pw:
        return "A password can't contain a line break."
    return None


def admins() -> list[str]:
    return [n for n, u in load_users().items() if u.get("role") == "admin"]


def target_user(name: str) -> dict:
    user = load_users().get(name)
    if user is None:
        raise HTTPException(404)
    return user


# ---------- pages ----------

@app.get("/login", response_class=HTMLResponse)
def login_page(request: Request):
    return templates.TemplateResponse(request, "login.html", {"error": None})


@app.post("/login")
def login(request: Request, name: str = Form(...), password: str = Form(...)):
    ip = client_ip(request)
    if too_many_failures(ip):
        return templates.TemplateResponse(request, "login.html",
                                          {"error": "Too many failed sign-ins. Try again in 10 minutes."}, status_code=429)
    user = load_users().get(name.strip())
    ok = False
    with verify_slots:
        try:
            # Unknown names take as long as known ones, so the page doesn't reveal who has an account.
            target = user["hash"] if user else DUMMY_HASH
            ok = hasher.verify(target, password) and user is not None
        except (Argon2Error, InvalidHashError, KeyError):
            ok = False
    if not ok:
        note_failure(ip)
        return templates.TemplateResponse(request, "login.html",
                                          {"error": "Wrong name or password."}, status_code=401)
    request.session.clear()
    request.session["user"] = user["name"]
    request.session["hash_check"] = user["hash"]
    if password == DEFAULT_PASSWORD:
        request.session["must_change"] = True
        return RedirectResponse("/first-password", status_code=303)
    return RedirectResponse("/", status_code=303)


@app.get("/first-password", response_class=HTMLResponse)
def first_password_page(request: Request, err: str | None = None):
    me = require(request, allow_default=True)
    if not request.session.get("must_change"):
        return RedirectResponse("/", status_code=303)
    return templates.TemplateResponse(request, "first_password.html",
                                      {"me": me, "err": err, "min_pw": MIN_PASSWORD})


@app.post("/first-password")
def first_password(request: Request, new: str = Form(...), again: str = Form(...)):
    me = require(request, allow_default=True)
    if not request.session.get("must_change"):
        return RedirectResponse("/", status_code=303)
    from urllib.parse import urlencode
    problem = new_password_problem(new, again)
    if not problem and new == DEFAULT_PASSWORD:
        problem = "Pick a password other than the default."
    if problem:
        return RedirectResponse("/first-password?" + urlencode({"err": problem}), status_code=303)
    ok, said = run_user_cmd(["passwd", me["name"]], new)
    if not ok:
        return RedirectResponse("/first-password?" + urlencode({"err": f"Not changed: {said}"}), status_code=303)
    audit(me["name"], client_ip(request), "replaced the default password")
    request.session.pop("must_change", None)
    request.session["hash_check"] = load_users()[me["name"]]["hash"]
    return back(msg="Password changed. Use the new one in PlanCraft too.", to="account")


@app.post("/logout")
def logout(request: Request):
    request.session.clear()
    return RedirectResponse("/login", status_code=303)


@app.get("/", response_class=HTMLResponse)
def dashboard(request: Request, msg: str | None = None, err: str | None = None):
    user = require(request)
    is_admin = user.get("role") == "admin"
    status = read_json(CONFIG / "background.json", 64 * 1024) or {}
    up = server_up()
    users = sorted(load_users().values(), key=lambda u: u["name"].lower())
    log = log_tail() if is_admin else []
    plans = list_plans(user)
    return templates.TemplateResponse(request, "dashboard.html", {
        "me": user, "is_admin": is_admin, "up": up, "status": status,
        "server_addr": f"{SERVER_HOST}:{SERVER_PORT}",
        "plans": plans, "library": list_library(), "roles": ROLES, "can_add_plans": can_add_plans(user),
        "max_plan_mb": MAX_PLAN_MB,
        "audit": audit_tail() if is_admin else [], "min_pw": MIN_PASSWORD,
        "users": [{"name": u["name"], "role": u.get("role", "viewer"), "plans": u.get("plans") or {}} for u in users],
        "log": log, "failed_signins": sum("failed sign-in" in line for line in log),
        "max_mb": MAX_UPLOAD_MB, "allowed": ", ".join(sorted(ALLOWED_EXT)),
        "msg": msg, "err": err,
    })


@app.get("/plans/{key:path}")
def download_plan(request: Request, key: str):
    user = require(request)
    path = (PLANS / key).resolve()
    if PLANS.resolve() not in path.parents or path.suffix != ".plancraft" or not path.is_file():
        raise HTTPException(404)
    if not can_see(user, path.relative_to(PLANS.resolve()).as_posix()):
        raise HTTPException(404)
    return FileResponse(path, filename=path.name)


def can_add_plans(user: dict) -> bool:
    return user.get("role") in ("editor", "admin")


@app.post("/plans")
async def upload_plan(request: Request, file: UploadFile):
    """Adds a new plan to the server's folder. Never replaces one: the server may have it open."""
    me = require(request)
    if not can_add_plans(me):
        raise HTTPException(403, detail="Editors and admins only")
    name = Path(file.filename or "").name.strip()
    if not (SAFE_NAME.match(name) and name.lower().endswith(".plancraft") and len(name.encode()) <= 255):
        return back(err="Not added: pick a .plancraft file whose name uses letters, numbers, spaces and . _ ( ) -.", to="plans")
    if any(p.name.lower() == name.lower() for p in PLANS.iterdir()):
        return back(err=f"Not added: {name} is already on the server. Rename your file, or open the server's copy in PlanCraft.", to="plans")
    data = await file.read(MAX_PLAN_MB * 1024 * 1024 + 1)
    if len(data) > MAX_PLAN_MB * 1024 * 1024:
        return back(err=f"Not added: {name} is over {MAX_PLAN_MB} MB, PlanCraft's limit.", to="plans")
    try:
        if not isinstance(json.loads(data.decode("utf-8")), dict):
            raise ValueError
    except (UnicodeDecodeError, ValueError):
        return back(err=f"Not added: {name} isn't a PlanCraft plan file.", to="plans")
    # Write a hidden temp file (the server ignores names starting with '.'), then link it into
    # place: link() fails if the name was taken meanwhile, so nothing is ever overwritten.
    fd, tmp = tempfile.mkstemp(dir=PLANS, prefix=".upload-", suffix=".tmp")
    try:
        with os.fdopen(fd, "wb") as out:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
        os.link(tmp, PLANS / name)
    except FileExistsError:
        return back(err=f"Not added: {name} appeared on the server meanwhile.", to="plans")
    finally:
        if os.path.exists(tmp):
            os.unlink(tmp)
    audit(me["name"], client_ip(request), f"added plan {name}")
    return back(msg=f"Added {name}. Open it in PlanCraft with File > Open from Server.", to="plans")


@app.get("/library/{name}")
def download_library(request: Request, name: str):
    require(request)
    path = library_path(name)
    if not path.is_file():
        raise HTTPException(404)
    return FileResponse(path, filename=path.name)


@app.post("/library")
async def upload(request: Request, file: UploadFile, replace: bool = Form(False)):
    require(request, admin=True)
    name = Path(file.filename or "").name.strip()
    if not SAFE_NAME.match(name) or Path(name).suffix.lower() not in ALLOWED_EXT:
        return back(err=f"Not uploaded: use letters, numbers, spaces and . _ ( ) - in the name, and one of {', '.join(sorted(ALLOWED_EXT))}.")
    target = library_path(name)
    if target.exists() and not replace:
        return back(err=f"{name} is already in the library. Tick Replace to overwrite it.")
    LIBRARY.mkdir(parents=True, exist_ok=True)
    limit = MAX_UPLOAD_MB * 1024 * 1024
    written = 0
    fd, tmp = tempfile.mkstemp(dir=LIBRARY, prefix=".upload-")
    try:
        with os.fdopen(fd, "wb") as out:
            while chunk := await file.read(1024 * 1024):
                written += len(chunk)
                if written > limit:
                    raise ValueError
                out.write(chunk)
        os.replace(tmp, target)   # atomic: nobody ever downloads half a file
    except ValueError:
        os.unlink(tmp)
        return back(err=f"Not uploaded: {name} is over {MAX_UPLOAD_MB} MB.")
    except BaseException:
        if os.path.exists(tmp):
            os.unlink(tmp)
        raise
    return back(msg=f"Uploaded {name}.")


@app.post("/library/{name}/delete")
def delete(request: Request, name: str):
    require(request, admin=True)
    path = library_path(name)
    if path.is_file():
        path.unlink()
        return back(msg=f"Deleted {name}.")
    return back(err=f"{name} wasn't there.")


def library_path(name: str) -> Path:
    if not SAFE_NAME.match(name):
        raise HTTPException(404)
    return LIBRARY / name


def back(msg: str | None = None, err: str | None = None, to: str = "library") -> RedirectResponse:
    from urllib.parse import urlencode
    q = urlencode({k: v for k, v in {"msg": msg, "err": err}.items() if v})
    return RedirectResponse(f"/?{q}#{to}" if q else f"/#{to}", status_code=303)


# ---------- accounts ----------

@app.post("/account/password")
def change_my_password(request: Request, current: str = Form(...), new: str = Form(...), again: str = Form(...)):
    me = require(request)
    if problem := confirm(request, me, current):
        return back(err=problem, to="account")
    if problem := new_password_problem(new, again):
        return back(err=problem, to="account")
    if new == DEFAULT_PASSWORD:
        return back(err="Pick a password other than the default.", to="account")
    ok, said = run_user_cmd(["passwd", me["name"]], new)
    if not ok:
        return back(err=f"Not changed: {said}", to="account")
    audit(me["name"], client_ip(request), "changed own password")
    fresh = load_users().get(me["name"])
    if fresh:   # keep this session signed in; others with the old password are signed out
        request.session["hash_check"] = fresh["hash"]
    return back(msg="Your password is changed.", to="account")


@app.post("/users")
def add_user(request: Request, name: str = Form(...), role: str = Form(...), new: str = Form(...),
             again: str = Form(...), confirm_password: str = Form(...)):
    me = require(request, admin=True)
    name = name.strip()
    if not USER_NAME.match(name):
        return back(err="Use 1 to 40 letters, numbers, dots, dashes or underscores for the name.", to="users")
    if role not in ROLES:
        return back(err="Pick a role.", to="users")
    if problem := confirm(request, me, confirm_password) or new_password_problem(new, again):
        return back(err=problem, to="users")
    ok, said = run_user_cmd(["add", name, "--role", role], new)
    if not ok:
        return back(err=f"Not added: {said}", to="users")
    audit(me["name"], client_ip(request), f"added {name} as {role}")
    return back(msg=f"Added {name} as {role}. Give them their password and ask them to change it.", to="users")


@app.post("/users/{name}/password")
def reset_password(request: Request, name: str, new: str = Form(...), again: str = Form(...),
                   confirm_password: str = Form(...)):
    me = require(request, admin=True)
    target = target_user(name)
    if problem := confirm(request, me, confirm_password) or new_password_problem(new, again):
        return back(err=problem, to="users")
    ok, said = run_user_cmd(["passwd", target["name"]], new)
    if not ok:
        return back(err=f"Not changed: {said}", to="users")
    audit(me["name"], client_ip(request), f"reset the password of {target['name']}")
    if target["name"] == me["name"]:
        request.session["hash_check"] = load_users()[me["name"]]["hash"]
    return back(msg=f"Reset the password of {target['name']}.", to="users")


@app.post("/users/{name}/role")
def change_role(request: Request, name: str, role: str = Form(...), plan: str = Form(""),
                confirm_password: str = Form(...)):
    me = require(request, admin=True)
    target = target_user(name)
    plan = plan.strip()
    allowed = ROLES + ("none",) if plan else ROLES
    if role not in allowed:
        return back(err="Pick a role.", to="users")
    if plan and plan not in {p.name for p in PLANS.glob("*.plancraft")}:
        return back(err=f"There is no plan called {plan}.", to="users")
    if not plan and target["name"] == me["name"] and role != "admin":
        return back(err="You can't take away your own admin role. Ask another admin.", to="users")
    if problem := confirm(request, me, confirm_password):
        return back(err=problem, to="users")
    args = ["role", target["name"], role] + (["--plan", plan] if plan else [])
    ok, said = run_user_cmd(args)
    if not ok:
        return back(err=f"Not changed: {said}", to="users")
    what = f"set {target['name']} to {role}" + (f" for {plan}" if plan else "")
    audit(me["name"], client_ip(request), what)
    return back(msg=what[0].upper() + what[1:] + ".", to="users")


@app.post("/users/{name}/remove")
def remove_user(request: Request, name: str, confirm_password: str = Form(...)):
    me = require(request, admin=True)
    target = target_user(name)
    if target["name"] == me["name"]:
        return back(err="You can't remove yourself. Ask another admin.", to="users")
    if target.get("role") == "admin" and len(admins()) <= 1:
        return back(err="That's the last admin. Make someone else admin first.", to="users")
    if problem := confirm(request, me, confirm_password):
        return back(err=problem, to="users")
    ok, said = run_user_cmd(["remove", target["name"]])
    if not ok:
        return back(err=f"Not removed: {said}", to="users")
    audit(me["name"], client_ip(request), f"removed {target['name']}")
    return back(msg=f"Removed {target['name']}. They're signed out of this page and can't sign in to the server.", to="users")


@app.get("/api/state")
def state(request: Request):
    """What the page polls every few seconds to stay current without a reload."""
    user = require(request)
    status = read_json(CONFIG / "background.json", 64 * 1024) or {}
    is_admin = user.get("role") == "admin"
    return {
        "up": server_up(),
        "version": status.get("version"),
        "plans": [{"key": p["key"], "open": p["open"], "saved": p["saved"], "size": p["size"]}
                  for p in list_plans(user)],
        "library": [f["name"] for f in list_library()],
        "users": [[u["name"], u.get("role"), u.get("plans") or {}] for u in
                  sorted(load_users().values(), key=lambda u: u["name"].lower())] if is_admin else
                 [[u["name"], u.get("role")] for u in sorted(load_users().values(), key=lambda u: u["name"].lower())],
        "log_size": (CONFIG / "server.log").stat().st_size if is_admin and (CONFIG / "server.log").exists() else 0,
    }


@app.get("/healthz")
def healthz():
    return {"ok": True}


DUMMY_HASH = hasher.hash(secrets.token_hex(16))
