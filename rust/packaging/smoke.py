"""Smoke-test the installed binary, its native stdio MCP transport, and backup restore."""

import json
import os
from pathlib import Path
from itertools import count
from queue import Queue
import subprocess
import sys
import tempfile
from threading import Thread


def smoke(binary, version):
    actual = subprocess.check_output([binary, "--version"], text=True, timeout=10)
    assert actual.strip() == f"plan {version}", actual
    with tempfile.TemporaryDirectory(prefix="plan-package-smoke-") as directory:
        env = os.environ | {"XDG_DATA_HOME": directory}
        process = subprocess.Popen(
            [binary, "--mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, encoding="utf-8",
        )
        messages = Queue()

        def receive():
            for line in process.stdout:
                messages.put(line)
            messages.put(None)

        Thread(target=receive, daemon=True).start()

        def send(method, params=None, id=None):
            message = {"jsonrpc": "2.0", "method": method}
            if params is not None:
                message["params"] = params
            if id is not None:
                message["id"] = id
            process.stdin.write(json.dumps(message) + "\n")
            process.stdin.flush()
            if id is None:
                return
            line = messages.get(timeout=15)
            assert line is not None, "MCP process exited without a response"
            response = json.loads(line)
            assert response.get("id") == id and "error" not in response, response
            return response["result"]

        try:
            result = send("initialize", {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "package smoke test", "version": "1"},
            }, id=1)
            assert result["serverInfo"]["version"] == version
            assert result["serverInfo"]["name"] == "plan"
            assert result["serverInfo"]["title"] == "爽记"
            send("notifications/initialized")
            tools = {tool["name"] for tool in send("tools/list", id=2)["tools"]}
            assert {"list_tasks", "create_task", "list_memos", "create_memo"} <= tools
            result = send("tools/call", {
                "name": "create_memo", "arguments": {"title": "Package probe", "body": "测试"},
            }, id=3)
            assert not result.get("isError", False), result
            assert Path(directory, "plan", "plan.memos.db").is_file()
            ids = count(4)

            def call(name, /, **args):
                result = send("tools/call", {"name": name, "arguments": args}, id=next(ids))
                assert not result.get("isError"), (name, result)
                return result["structuredContent"]

            assert {"list_habits", "list_notifications", "get_schedule",
                    "configure_project_statuses", "get_focus", "get_notification_settings"} <= tools
            habit = call("create_habit", name="阅读", reminder_time="20:30")["habit"]
            assert call("set_habit_checkin", habit_id=habit["id"], checked=True)["changed"]
            assert not call("set_habit_checkin", habit_id=habit["id"], checked=True)["changed"]
            assert call("get_habit", habit_id=habit["id"])["habit"]["checked_today"]
            project = call("create_project", name="测试项目")["project"]
            call("configure_project_statuses", project_id=project["id"],
                 expected_statuses=[], statuses=[{"name": "进行中"}])
            task = call("create_task", project_id=project["id"], title="评审",
                        workflow_status="进行中", reminder_minutes=20,
                        due_date="2030-05-20 10:00")["task"]
            assert task["reminder_minutes"] == 20
            assert call("get_task", task_id=task["id"])["task"]["workflow_status"] == "进行中"
            timer = call("start_focus", task_id=task["id"], minutes=25)["timer"]
            call("control_focus", timer_id=timer["id"], expected_revision=timer["revision"],
                 action="cancel")
            assert call("get_focus")["timer"] is None
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()

        backup = subprocess.check_output([binary, "--export-backup"], env=env, timeout=15)
        snapshot = Path(directory, "plan-backup.json")
        snapshot.write_bytes(backup)
        restored_env = env | {"XDG_DATA_HOME": str(Path(directory, "restored"))}
        for _ in range(2):
            subprocess.run(
                [binary, "--import-backup", snapshot], env=restored_env,
                stdout=subprocess.DEVNULL, check=True, timeout=15,
            )
        restored = subprocess.check_output(
            [binary, "--export-backup"], env=restored_env, timeout=15,
        )
        assert json.loads(restored) == json.loads(backup)
    print(f"Installed plan {version} responds over MCP stdio and restores its backup")


if __name__ == "__main__":
    smoke(*sys.argv[1:])
