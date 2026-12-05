"""Run the ORIGINAL fashiondb.explorer with a mocked `gradio` and call its list/outfit callbacks (cwd = workdir)."""
import argparse
import json
import sys
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))
gr = mock.MagicMock()
sys.modules["gradio"] = gr
from fashiondb import explorer  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("--db", default=None)
ap.add_argument("--category", default="all")
ap.add_argument("--min-conf", type=float, default=0.0)
ap.add_argument("--query", default="")
ap.add_argument("--outfit", default=None)
a = ap.parse_args()
explorer.build_app(a.db)
list_filtered, outfit_test = [c.args[0] for c in gr.Button.return_value.click.call_args_list]
rows = outfit_test(a.outfit) if a.outfit is not None else list_filtered(a.category, a.min_conf, a.query)
print(json.dumps(rows))
