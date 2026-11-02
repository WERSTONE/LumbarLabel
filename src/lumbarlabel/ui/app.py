"""Qt application bootstrap."""
from __future__ import annotations

import sys
from pathlib import Path

from PySide6.QtWidgets import QApplication

from .main_window import MainWindow
from .theme import apply_theme

__all__ = ["apply_theme", "main"]


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv if argv is None else argv)
    app = QApplication(argv)
    app.setApplicationName("LumbarLabel")
    app.setApplicationDisplayName("LumbarLabel")
    apply_theme(app)

    window = MainWindow()
    window.show()
    if len(argv) > 1:
        candidate = Path(argv[1])
        if candidate.is_dir():
            window.open_subject(candidate)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
