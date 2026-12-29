"""Shared API server state (data root, locks, image cache, agent manager)."""
from __future__ import annotations

from collections import OrderedDict
from pathlib import Path
import threading
from typing import Any

from ..core import agent as core_agent
from ..core import mcp_ops
from .history import _FileSnapshot, _HistoryState, _record_history

IMAGE_CACHE_SIZE = 48


class ApiState:
    """Shared server configuration and small in-memory image cache."""

    def __init__(
        self,
        data_root: str | Path | None = None,
        static_dir: str | Path | None = None,
    ) -> None:
        root = data_root if data_root is not None else mcp_ops.default_data_root()
        self.data_root = Path(root).expanduser().resolve()
        self.static_dir = (
            Path(static_dir).expanduser().resolve() if static_dir else None
        )
        # Serialize sidecar-side mutations; external MCP writers are still
        # detected by Session's frame file signature check.
        self.mutation_lock = threading.Lock()
        self.agent_manager = core_agent.AgentManager(
            self.data_root,
            mutation_lock=self.mutation_lock,
            history_callback=self._record_agent_history,
        )
        self._cache_lock = threading.Lock()
        self._history_lock = threading.Lock()
        self._histories: dict[str, _HistoryState] = {}
        self._image_cache: OrderedDict[tuple[Any, ...], bytes] = OrderedDict()

    def history_for(self, root: Path) -> _HistoryState:
        key = str(Path(root).resolve())
        with self._history_lock:
            return self._histories.setdefault(key, _HistoryState())

    def _record_agent_history(
        self, root: Path, label: str, before: dict[Path, bytes | None]
    ) -> None:
        snapshots = [
            _FileSnapshot(
                path=Path(path),
                existed=data is not None,
                data=bytes(data or b""),
            )
            for path, data in before.items()
        ]
        if snapshots:
            _record_history(self, root, label, snapshots)

    def cache_get(self, key: tuple[Any, ...]) -> bytes | None:
        with self._cache_lock:
            value = self._image_cache.get(key)
            if value is not None:
                self._image_cache.move_to_end(key)
            return value

    def cache_put(self, key: tuple[Any, ...], value: bytes) -> None:
        with self._cache_lock:
            self._image_cache[key] = value
            self._image_cache.move_to_end(key)
            while len(self._image_cache) > IMAGE_CACHE_SIZE:
                self._image_cache.popitem(last=False)
