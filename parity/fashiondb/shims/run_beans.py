"""run_beans.py <script.py> args... : run an ORIGINAL beans script as __main__ with model stubs; cwd = workdir.

Documented workaround: discover_and_extract.py only imports `json` under `if __name__ == '__main__'`, so
run_domain(out_file=...) raises NameError when used as a module (as run.py full does).  We inject `json`
into the module namespace before it runs so the rest of the pipeline can be compared.
"""
import builtins
import json
import runpy
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
BEANS = ROOT / "beans"
sys.path.insert(0, str(BEANS))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import stubs

script = sys.argv[1]
stubs.install(extract_stub=script != "extract.py")
if script == "discover_and_extract.py":
    builtins.json = json  # module-level NameError workaround (see docstring); harmless for others
sys.argv = [str(BEANS / script)] + sys.argv[2:]
import discover_and_extract  # noqa: E402  (pre-import so run.py's late import sees json)

discover_and_extract.json = json
runpy.run_path(str(BEANS / script), run_name="__main__")
