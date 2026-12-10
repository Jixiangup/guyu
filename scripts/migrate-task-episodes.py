#!/usr/bin/env python3
"""把任务状态库里旧的单集字段 episode 迁移为目标集号集合 episodes。

背景：任务契约只保留 `episodes`（单集 `[100]`，多集 `[100, 101]`）。旧版本的
`tasks.req_json` 可能只在 `episode` 字段保存集号；宿主现在会明确拒绝这种记录，
不会静默把它当成补全任务。本脚本只做这一项数据转换，不启动宿主、不执行任务。

用法：
    python3 scripts/migrate-task-episodes.py --dry-run
    python3 scripts/migrate-task-episodes.py
    python3 scripts/migrate-task-episodes.py --db /path/to/guyu.db

默认迁移仓库下的 `state/guyu.db`。写入前会自动用 SQLite 备份 API 在库旁边生成
`guyu.db.bak-<时间>`；`--dry-run` 只报告将要改动的记录，不备份也不写入。
脚本可以重复执行：已经迁移过的记录会被跳过。
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import sys
from datetime import datetime
from pathlib import Path

MAX_EPISODE = 9999
DEFAULT_DB = Path(__file__).resolve().parent.parent / "state" / "guyu.db"


class MigrationError(Exception):
    """无法安全迁移的数据或数据库状态。"""


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="把任务 req_json 的 episode 字段迁移为 episodes 集号集合。"
    )
    parser.add_argument(
        "--db",
        action="append",
        type=Path,
        help="状态库路径，可重复；缺省为 state/guyu.db",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="只列出将要迁移的记录，不备份也不写入",
    )
    parser.add_argument(
        "--no-backup",
        action="store_true",
        help="跳过自动备份（不建议；仅在已有外部备份时使用）",
    )
    return parser.parse_args()


def validate_episode(value: object, task_id: int, field: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= MAX_EPISODE:
        raise MigrationError(
            f"任务 {task_id} 的 {field} 不是 0 到 {MAX_EPISODE} 之间的整数：{value!r}"
        )
    return value


def normalized_episodes(values: object, task_id: int) -> list[int]:
    if not isinstance(values, list):
        raise MigrationError(f"任务 {task_id} 的 episodes 不是数组：{values!r}")
    episodes = [validate_episode(value, task_id, "episodes") for value in values]
    return sorted(set(episodes))


def migrate_request(task_id: int, req_json: str) -> tuple[str | None, str]:
    """返回 (迁移后的 JSON 或 None, 说明)。None 表示不需要改动。"""
    try:
        request = json.loads(req_json)
    except json.JSONDecodeError as error:
        raise MigrationError(f"任务 {task_id} 的 req_json 不是合法 JSON：{error}") from error
    if not isinstance(request, dict):
        raise MigrationError(f"任务 {task_id} 的 req_json 不是 JSON 对象")

    if "episode" not in request:
        return None, ""

    episode = request["episode"]
    episode = None if episode is None else validate_episode(episode, task_id, "episode")
    episodes = normalized_episodes(request.get("episodes", []), task_id)

    if episode is not None and episodes and episodes != [episode]:
        raise MigrationError(
            f"任务 {task_id} 同时有 episode={episode} 与 episodes={episodes}，"
            "两者不一致，无法判断应以哪个为准；请人工核对后重试"
        )

    if not episodes and episode is not None:
        episodes = [episode]
        detail = f"episode={episode} -> episodes={episodes}"
    elif episodes:
        detail = f"删除重复的 episode={episode}，保留 episodes={episodes}"
    else:
        detail = "删除空 episode"

    request.pop("episode")
    if episodes:
        request["episodes"] = episodes
    else:
        request.pop("episodes", None)
    migrated = json.dumps(request, ensure_ascii=False, separators=(",", ":"))
    return migrated, detail


def backup_database(connection: sqlite3.Connection, db_path: Path) -> Path:
    stamp = datetime.now().strftime("%Y%m%d-%H%M%S")
    backup_path = db_path.with_name(f"{db_path.name}.bak-{stamp}")
    suffix = 1
    while backup_path.exists():
        backup_path = db_path.with_name(f"{db_path.name}.bak-{stamp}-{suffix}")
        suffix += 1
    target = sqlite3.connect(backup_path)
    try:
        connection.backup(target)
    finally:
        target.close()
    return backup_path


def migrate_database(db_path: Path, dry_run: bool, no_backup: bool) -> bool:
    if not db_path.is_file():
        raise MigrationError(f"状态库不存在：{db_path}")

    connection = sqlite3.connect(db_path, timeout=30)
    connection.execute("PRAGMA busy_timeout = 30000")
    try:
        rows = connection.execute(
            "SELECT id, req_json FROM tasks ORDER BY id"
        ).fetchall()
        pending: list[tuple[int, str, str]] = []
        for task_id, req_json in rows:
            migrated, detail = migrate_request(task_id, req_json)
            if migrated is not None:
                pending.append((task_id, migrated, detail))

        if not pending:
            print(f"{db_path}: 没有需要迁移的记录")
            return True

        print(f"{db_path}: 找到 {len(pending)} 条使用旧 episode 字段的任务")
        for task_id, _, detail in pending[:20]:
            print(f"  任务 {task_id}: {detail}")
        if len(pending) > 20:
            print(f"  ……其余 {len(pending) - 20} 条省略")

        if dry_run:
            print("dry-run：未备份、未写入")
            return True

        backup_path = None
        if not no_backup:
            backup_path = backup_database(connection, db_path)
            print(f"已备份到 {backup_path}")

        with connection:
            connection.executemany(
                "UPDATE tasks SET req_json = ?2 WHERE id = ?1",
                [(task_id, migrated) for task_id, migrated, _ in pending],
            )
        print(f"已迁移 {len(pending)} 条任务")
        if backup_path is not None:
            print(f"回滚方式：停止宿主，用 {backup_path} 覆盖 {db_path}")
        return True
    finally:
        connection.close()


def main() -> int:
    args = parse_args()
    databases = args.db or [DEFAULT_DB]
    failed = False
    for db_path in databases:
        try:
            migrate_database(db_path, args.dry_run, args.no_backup)
        except (MigrationError, sqlite3.Error) as error:
            print(f"{db_path}: 迁移失败：{error}", file=sys.stderr)
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
