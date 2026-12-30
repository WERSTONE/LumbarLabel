"""Shared API server state (data root, locks, image cache, agent manager)."""
from __future__ import annotations

from collections import OrderedDict
from pathlib import Path
import threading
from typing import Any

from ..core import agent as core_agent
from ..core import mcp_ops
from ..core.app_settings import write_data_root_setting
from .history import _FileSnapshot, _HistoryState, _record_history

IMAGE_CACHE_SIZE = 48
THUMBNAIL_CACHE_SIZE = 320


def _prepare_data_root(root: Path) -> str | None:
    """Ensure *root* is a directory and return a localized error if not."""
    try:
        exists = root.exists()
    except OSError:
        return f"无法访问数据目录，请检查路径或权限：{root}"
    if exists:
        try:
            is_dir = root.is_dir()
        except OSError:
            return f"无法访问数据目录，请检查路径或权限：{root}"
        if not is_dir:
            return f"路径不是目录：{root}"
    try:
        root.mkdir(parents=True, exist_ok=True)
    except OSError:
        return f"无法创建数据目录，请检查路径或权限：{root}"
    try:
        if not root.is_dir():
            return f"路径不是目录：{root}"
    except OSError:
        return f"无法访问数据目录，请检查路径或权限：{root}"
    return None


class ApiState:
    """Shared server configuration and small in-memory image cache."""

    def __init__(
        self,
        data_root: str | Path | None = None,
        static_dir: str | Path | None = None,
    ) -> None:
        root = data_root if data_root is not None else mcp_ops.default_data_root()
        self.data_root = Path(root).expanduser().resolve()
        self.data_root_error: str | None = _prepare_data_root(self.data_root)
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
        self._thumbnail_cache: OrderedDict[tuple[Any, ...], bytes] = OrderedDict()


    def set_data_root(self, value: str | Path) -> Path:
        """Switch the active data root and persist it for the next launch."""
        root = Path(value).expanduser().resolve()
        problem = _prepare_data_root(root)
        if problem is not None:
            raise ValueError(problem)
        with self.mutation_lock:
            # Persist before switching state so a failed write leaves the
            # current root untouched, and serialize concurrent switches.
            try:
                write_data_root_setting(root)
            except OSError:
                raise ValueError(
                    f"无法保存数据目录设置，请检查配置目录权限：{root}"
                ) from None
            self.agent_manager.cancel_active_jobs()
            self.data_root = root
            self.data_root_error = None
            self.agent_manager.data_root = root
            with self._cache_lock:
                self._image_cache.clear()
                self._thumbnail_cache.clear()
        return root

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

    def _cache_for(
        self, kind: str = "image"
    ) -> tuple[OrderedDict[tuple[Any, ...], bytes], int]:
        if kind == "thumbnail":
            return self._thumbnail_cache, THUMBNAIL_CACHE_SIZE
        if kind == "image":
            return self._image_cache, IMAGE_CACHE_SIZE
        raise ValueError(f"unknown cache kind: {kind!r}")

    def cache_get(
        self, key: tuple[Any, ...], *, kind: str = "image"
    ) -> bytes | None:
        with self._cache_lock:
            cache, _limit = self._cache_for(kind)
            value = cache.get(key)
            if value is not None:
                cache.move_to_end(key)
            return value

    def cache_put(
        self, key: tuple[Any, ...], value: bytes, *, kind: str = "image"
    ) -> None:
        with self._cache_lock:
            cache, limit = self._cache_for(kind)
            cache[key] = value
            cache.move_to_end(key)
            while len(cache) > limit:
                cache.popitem(last=False)
