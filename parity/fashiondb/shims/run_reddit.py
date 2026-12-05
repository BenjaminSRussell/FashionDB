"""Run the ORIGINAL reddit_db/scrape_malefashion.py main() against the praw shim, cwd = workdir.

Source patch: the original uses a nested double-quote f-string (Python >= 3.12 only); it is rewritten to
single quotes so it imports on 3.11. The atexit emergency-save hook is unregistered (it prints/re-saves at every exit).
"""
import atexit
import json
import sys
import types
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "parity" / "fashiondb" / "shims"))
import praw_shim

sys.modules["praw"] = praw_shim
sys.modules["prawcore"] = praw_shim
sys.path.insert(0, str(ROOT / "reddit_db"))

src = (ROOT / "reddit_db" / "scrape_malefashion.py").read_text(encoding="utf-8")
src = src.replace('getattr(submission, "id", "")', "getattr(submission, 'id', '')")
# POSIX rename semantics: Path.rename() raises FileExistsError on Windows when the .backup already exists,
# which would turn every second save into an "emergency save"; os.replace() overwrites like POSIX rename.
# The original registers an atexit hook that re-saves and prints an "INTERRUPT DETECTED" block on EVERY exit
# (even normal ones). That is not reproduced in Rust (Ctrl-C handling is), so it is disabled for the goldens.
src = src.replace("atexit.register(handle_emergency_shutdown)", "pass")
src = src.replace("target_path.rename(backup_path)", "__import__('os').replace(target_path, backup_path)")
mod = types.ModuleType("scrape_malefashion")
mod.__file__ = str(ROOT / "reddit_db" / "scrape_malefashion.py")
cwd = Path.cwd()
# module-level config reads are relative to the file; redirect to cwd (the workdir) by patching paths in source
src = src.replace(
    "BASE_DIR: Path = Path(__file__).resolve().parent",
    f"BASE_DIR: Path = Path({str(cwd / 'reddit_db')!r})",
)
exec(compile(src, mod.__file__, "exec"), mod.__dict__)
sys.argv = ["scrape_malefashion.py"] + sys.argv[1:]
mod.main()
