import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))


@pytest.fixture(autouse=True)
def _isolate_app_config_dir(tmp_path, monkeypatch):
    """Prevent tests from touching the real ~/.lumbarlabel config directory."""
    monkeypatch.setenv(
        "LUMBARLABEL_CONFIG_DIR", str(tmp_path / "lumbarlabel-config")
    )
