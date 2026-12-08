#!/usr/bin/env python3
"""谷雨 Telegram bot 示例。

接入方是独立于宿主的外部进程：bot 只持有自己的 Telegram 凭据，业务全部走宿主的 HTTP API，
宿主内不含任何 Telegram 代码。只用标准库。
"""
import json
import os
import sys
import threading
import time
import urllib.error
import urllib.request

KINDS = ("tv", "movie", "anime")
CFG = {}
# 空 ProxyHandler 会忽略 HTTP_PROXY 等环境变量：宿主通常在本机或内网，不该被代理带偏。
DIRECT = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def parse_od(text):
    """解析 `/od 剧名 [集数] [tv|movie|anime]`；不是 /od 命令或缺剧名时返回 None。"""
    parts = (text or "").split()
    if not parts or parts[0].split("@")[0] != "/od":
        return None
    args, kind, episode = parts[1:], "tv", None
    # 至少留一个词给剧名，这样 `/od 1917` 里的 1917 仍是剧名而不是集数。
    if len(args) > 1 and args[-1] in KINDS:
        kind = args.pop()
    if len(args) > 1 and args[-1].isascii() and args[-1].isdigit():
        episode = int(args.pop())
    if not args:
        return None
    task = {"title": " ".join(args), "kind": kind}
    if episode is not None:
        task["episode"] = episode
    return task


def request(opener, method, url, body=None, headers=None, timeout=15):
    """返回 (状态码, 响应头, JSON)；网络失败时状态码为 0。"""
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method,
                                 headers={"Content-Type": "application/json", **(headers or {})})
    try:
        with opener.open(req, timeout=timeout) as resp:
            status, response_headers, raw = resp.status, resp.headers, resp.read()
    except urllib.error.HTTPError as error:
        status, response_headers, raw = error.code, error.headers, error.read()
    except OSError as error:
        return 0, {}, {"error": {"message": f"无法连接：{error}"}}
    try:
        return status, response_headers, json.loads(raw or b"{}")
    except ValueError:
        return status, response_headers, {}


def guyu(method, path, body=None, key=None):
    headers = {"Authorization": "Bearer " + CFG["api_token"]}
    if key:
        headers["Idempotency-Key"] = key
    for _ in range(3):
        status, response_headers, payload = request(DIRECT, method, CFG["url"] + path, body, headers)
        if status != 429:
            break
        wait = response_headers.get("Retry-After", "")
        time.sleep(min(int(wait), 60) if wait.isdigit() else 5)
    return status, payload


def fail_text(status, payload):
    message = (payload.get("error") or {}).get("message") or f"HTTP {status}"
    if status in (401, 403):
        return f"宿主拒绝了 bot 的凭据，请检查 GUYU_API_TOKEN：{message}"
    return f"宿主暂时不可用，稍后再试：{message}" if status in (0, 429) or status >= 500 else message


def say(chat_id, text):
    status, _, payload = request(CFG["telegram"], "POST", f"{CFG['api']}/sendMessage",
                                 {"chat_id": chat_id, "text": text[:4000]})
    if status != 200:
        print(f"sendMessage 失败：{payload}", file=sys.stderr)


def describe(task):
    head = f"任务 {task['id']}《{task['title']}》"
    if task["stage"] == "failed":
        return f"{head}失败：{task.get('error', '未知原因')}"
    if task["stage"] == "deciding" and task.get("candidates"):
        lines = [f"{head}需要选择候选，回复 /pick {task['id']} <序号>："]
        for index, item in enumerate(task["candidates"], 1):
            size = f"{item['size'] / 2**30:.1f} GiB" if "size" in item else "大小未知"
            lines.append(f"{index}. {item['title']} [{item['source']}] {size}")
        return "\n".join(lines)
    return f"{head}{task['stage']} {task['progress']}% {task.get('message', '')}".strip()


def track(chat_id, task):
    # 为简单起见轮询而不是订阅 WebSocket，替代方案见 README。
    last = (task["stage"], False)
    for _ in range(200):
        time.sleep(3)
        status, current = guyu("GET", f"/api/v1/tasks/{task['id']}")
        if status in (401, 403, 404):
            return say(chat_id, fail_text(status, current))
        if status != 200:
            continue
        # 候选可能晚于 deciding 阶段出现，所以「是否有候选」也算进变化。
        key = (current["stage"], current["stage"] == "deciding" and bool(current.get("candidates")))
        if key != last:
            last = key
            say(chat_id, describe(current))
        if current["stage"] in ("done", "failed", "cancelled"):
            return
    say(chat_id, f"任务 {task['id']} 超过 10 分钟仍未结束，bot 不再跟踪，可用 /cancel {task['id']} 取消。")


def create_task(chat_id, update_id, spec):
    status, task = guyu("POST", "/api/v1/tasks", spec, key=f"tg-{update_id}")
    if status != 201:
        return say(chat_id, fail_text(status, task))
    say(chat_id, f"已创建任务 {task['id']}")
    threading.Thread(target=track, args=(chat_id, task), daemon=True).start()


def pick(chat_id, task_id, number):
    status, task = guyu("GET", f"/api/v1/tasks/{task_id}")
    if status != 200:
        return say(chat_id, fail_text(status, task))
    candidates = task.get("candidates") or []
    if not (number.isascii() and number.isdigit() and 1 <= int(number) <= len(candidates)):
        return say(chat_id, f"序号无效，可选 1 到 {len(candidates)}")
    # 用户看到的是序号，宿主认的是 candidate id；每次现查，bot 重启后序号仍然有效。
    status, payload = guyu("POST", f"/api/v1/tasks/{task_id}/candidates/{candidates[int(number) - 1]['id']}/confirm")
    if status == 202:
        return say(chat_id, "已确认，继续处理")
    if (payload.get("error") or {}).get("code") == "candidate_already_chosen":
        return say(chat_id, "已被他人选定")
    say(chat_id, fail_text(status, payload))


def cancel(chat_id, task_id):
    status, payload = guyu("POST", f"/api/v1/tasks/{task_id}/cancel")
    if (payload.get("error") or {}).get("code") == "task_finished":
        return say(chat_id, "任务已结束，无法取消")
    say(chat_id, f"已取消任务 {task_id}" if status == 200 else fail_text(status, payload))


def handle(update):
    message = update.get("message") or {}
    if (message.get("from") or {}).get("id") != CFG["admin_id"]:
        return
    chat_id, text = message["chat"]["id"], message.get("text", "")
    command, *args = text.split() or [""]
    spec = parse_od(text)
    if spec:
        create_task(chat_id, update["update_id"], spec)
    elif command.split("@")[0] == "/pick" and len(args) == 2:
        pick(chat_id, *args)
    elif command.split("@")[0] == "/cancel" and len(args) == 1:
        cancel(chat_id, *args)


def main():
    missing = [n for n in ("TELEGRAM_BOT_TOKEN", "TELEGRAM_ADMIN_ID", "GUYU_API_TOKEN") if not os.environ.get(n)]
    if missing or not os.environ["TELEGRAM_ADMIN_ID"].isdigit():
        sys.exit(f"缺少或无效的环境变量：{', '.join(missing) or 'TELEGRAM_ADMIN_ID（须为数字）'}")
    proxy = os.environ.get("TELEGRAM_PROXY_URL")
    handlers = [urllib.request.ProxyHandler({"http": proxy, "https": proxy})] if proxy else []
    CFG.update(
        api=f"https://api.telegram.org/bot{os.environ['TELEGRAM_BOT_TOKEN']}",
        admin_id=int(os.environ["TELEGRAM_ADMIN_ID"]),
        api_token=os.environ["GUYU_API_TOKEN"],
        url=os.environ.get("GUYU_URL", "http://127.0.0.1:8080").rstrip("/"),
        telegram=urllib.request.build_opener(*handlers),
    )
    offset = 0
    while True:
        status, _, payload = request(CFG["telegram"], "POST", f"{CFG['api']}/getUpdates",
                                     {"timeout": 30, "offset": offset}, timeout=40)
        if status != 200:
            print(f"getUpdates 失败：{payload}", file=sys.stderr)
            time.sleep(5)
            continue
        for update in payload.get("result", []):
            offset = update["update_id"] + 1
            try:
                handle(update)
            except Exception as error:  # 一条消息出错不能让整个 bot 退出
                print(f"处理 update {update['update_id']} 出错：{error!r}", file=sys.stderr)


if __name__ == "__main__":
    main()
