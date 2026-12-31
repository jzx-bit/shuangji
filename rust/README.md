# 爽记

![爽记 desktop](assets/plan-cover.webp)

爽记 is a local task manager for Ubuntu and Windows. The desktop and MCP server are built from the same Rust crate. The executable, MCP identifier and profile directory retain the name `plan` for compatibility.

See [Releases](https://github.com/jzx-bit/shuangji/releases) for published builds. To build from source, run these commands from the `rust/` directory.

```sh
cargo build --release --locked
./target/release/plan
```

爽记 opens on **今天** with tasks due today and overdue tasks. **待办** shows all open tasks across projects, including tasks with no assigned project. Press Enter in the task search field to create a task from the text. In **今天** it defaults to today's date.

Click the logo or the sidebar info button to see the running version and view GitHub releases. When the sidebar is collapsed, use **设置 → 关于爽记**.

The sidebar combines task lists, workspaces, projects and tags. Press Alt+L to fold or expand it. Click a date in the side calendar to preview the agenda. Use the arrow to open the day view, or **+** to add a task for that date. The progress ring covers tasks due today. Overdue tasks are counted separately in the header.

In quick entry, type a title and a date together, for example `明天开会`, `交报告下周一`, `2027年1月5日下午三点开会 #工作 !1` or `半小时后休息`. Keep spaces before labels and priority flags. The preview shows the local deadline before you press Enter. **按原文添加** keeps the original title and the view's default date.

Dates include 今天, 昨天, 前天, 明天, 后天, 大后天, 本周五, 下周一, 月底, 上个月, 下个月15号, 3天后 and 两周后. A bare weekday means its next occurrence including today. A month shift uses the same day, clamped to the end of a shorter month. A missing year uses the next occurrence. Explicit dates accept `2027年1月5日`, `2027-01-05`, `2027/1/5`, `2027.1.5` and `20270105`. Dates without a clock time use the all-day reminder preference.

Use Ctrl+K to find a task, project or memo across lists. Narrow the results with the category tabs. Matching text in task notes and memo bodies appears below the title. Select a result with the arrow keys and press Enter to open it. Ctrl+F searches only the current list. When no text field has focus, use ↑ and ↓ to browse expanded groups and Space to toggle the open task. In the task list, Ctrl+click toggles selection, Shift+click extends it, and Ctrl+A selects the tasks in expanded groups. Use the selection bar to change date, project, priority or completion, or drag the selection onto a project, label or date. Esc cancels. Ctrl+Z undoes the latest supported change while the undo prompt is visible and no text field has focus. Click **顺延** to reschedule only the visible overdue group. A stale revision cancels the whole batch.

Right-click a task or open its **···** menu and choose **删除任务**. Check the task title, project and deadline before choosing **确认删除**. Esc cancels. Deletion is permanent. Save or discard any unsaved changes to that task first.

Click the date on a task row to change it without opening the editor. Choose **开始专注** from the row menu to start a timer for the task. The left rail shows the time while you work in other views. 爽记 asks before closing with unsaved task drafts. Running and paused timers are shared with MCP and survive closing the window.

Open a task to edit it in the detail panel. Press Enter in the title or Ctrl+Enter elsewhere to save. Right-click a task and choose **复制为新任务** to prepare a separate draft with the same notes, project, labels and dates. An external change refreshes an untouched editor. If you already have local changes, choose **另存为新任务** to keep both versions or discard the draft to reload the original. Changing lists closes that panel. Press Esc to close it without changing lists. Unsubmitted edits stay in the current window as a draft until you reopen the task and save or discard them.

Drag a task title or its grip to reorder it within a group. The search field becomes a row of drop targets while dragging. You can also drop onto a project, a label, a date, or a quadrant. A calendar move keeps the original duration and time of day. Crossing the urgency boundary in **四象限** moves the deadline to today or tomorrow. Crossing the importance boundary sets high or low priority. Check the preview before releasing, press Esc to cancel, or use **撤销** within seven seconds. Right-click a task for quick actions.

Open a project and click **状态设置** or right-click its name and choose **项目状态设置**. Add, rename and reorder intermediate statuses or start with **开发项目** or **日常计划**. **待完成** and **已完成** are fixed. **全部待办** includes every intermediate status. Only **已完成** counts as complete. Click a task's status badge or drag tasks onto a status filter to change their status. Quick entry uses the selected intermediate status. Choose the project in **摘要** to filter its report by status.

Reopening a task restores the previous intermediate status. Moving between projects clears that assignment. Removing a status resets its open tasks to **待完成** and preserves completion dates. JSON exports with project statuses use backup format 2. Use this build or later to import them. Format 1 imports remain supported.

MCP `list_projects` returns `workflow_statuses`. Use the exact name in `workflow_status` with `list_tasks`, `create_task` or `update_task`. Create tasks in an open status. Use `set_task_completed` to complete or reopen them.

Switch a project between **列表** and **看板** using Alt+B. A board includes completed tasks and every configured intermediate status. Drag one or more cards to another column, or choose **修改状态** from a card menu. Use **+** in an open column to create a task in that status. In list view, **组内排序** offers single-step moves. The keyboard settings let you rebind the sidebar and board commands.

Manual order is stored in the task database and included in SQLite snapshots. JSON exports contain task data without the manual sort order.

Open **日历** in the sidebar to browse tasks by due date. Switch between **月视图**, **周视图** and **日视图**. Click the +N count in a crowded month cell or double-click a week header to see the full day. Drag a task onto another date at the top of the day view to reschedule it. **只看待办** hides completed tasks across all three calendar views. Select a date in the monthly calendar to see its agenda, double-click a date to create a task, or click a task to open its details. Shift+scroll moves one month, week or day at a time. The weekly calendar shows the tasks for Monday through Sunday and lets you add a task from any day. New tasks created from the calendar start with the selected date as their due date. You can also pick a date from a task’s editor.

Open **甘特图** to view tasks grouped by project. Click a project heading to fold or expand it, or check **只看待办** to hide completed rows. Use the project selector and the 2-, 4- or 12-week scale. A task with both dates spans the days from its start through its deadline. With one date it appears as a milestone.

On an unscheduled row, drag across the timeline in either direction to set both dates. Double-click a day to set just the deadline. Drag the middle of a bar to move both dates. Drag a visible end to change that date, or drag a milestone to move its single date. Release to save or press Esc to cancel.

The default keys are Ctrl+1 for the month, Ctrl+2 for the week, Ctrl+3 for the Gantt chart, Ctrl+4 for the day, Ctrl+N to add a task and Ctrl+F to search. Alt+← and Alt+→ move the active timeline, and Alt+Home returns to today. Press F1 or click the question mark. Select the current shortcut to record a new one, or use the adjacent × to clear it. Changes are saved to `$XDG_CONFIG_HOME/plan/shortcuts.json` or `~/.config/plan/shortcuts.json`.

The default database is `$XDG_DATA_HOME/plan/plan.db` or `~/.local/share/plan/plan.db` on Ubuntu, and `%LOCALAPPDATA%\plan\plan.db` on Windows. For an isolated profile, pass `--database` with an absolute database path to the desktop and MCP commands.

Open **备忘录** to read formatted Markdown. The panel button in the editor hides or reveals the note list. Ctrl+F brings the list back and focuses search. Enter moves from the memo title into the body. In memo search, Enter opens the first result and Esc clears the search. Choose **编辑** to apply headings, bold, italics, strikethrough, lists, checklists, quotes or inline code. Switch to **预览** to read and check off items. Ctrl+E switches between editing and preview. In narrow windows, **···** holds the extra formatting actions. The **复制** button in a code block copies a single code block without the Markdown fences. Edits save automatically. **复制正文** copies the Markdown source, including line breaks. Notes use a separate SQLite file beside the task database, named `plan.memos.db` for the default profile.

In memo and task note editors, press Ctrl+Shift+K or click **代码块** to insert an editable code block. The shortcut also wraps selected text. Use the language picker at the bottom right. Tab and Shift+Tab change indentation. Press ↓ at the end of the block to continue in the paragraph below. JSON blocks have explicit **格式化** and **压缩** actions, with line and column feedback for invalid JSON. Formatting preserves key order, duplicate keys, numeric spelling and string escapes. Use **源码** in a memo for the full Markdown including fence markers. Nested or unfinished Markdown fences can be edited there. Markdown fences such as `~~~sql` work in both editing and preview. 爽记 also recognizes some standalone SQL and JSON snippets. Highlighting runs locally. In preview, click the language label to fold a multiline block. Toggle **换行** or use Shift+scroll to read long lines. Copying keeps the code and omits the line numbers. To keep large pastes responsive, highlighting stops before a line over 4 KiB or once the block would exceed 64 KiB. The rest remains readable and copyable.

Task notes share the same editor and preview. Use **保存修改** to keep edits and checklist changes. The header contains the completion, date and priority controls. Click the date text for scheduling options, or **···** in the footer to manage labels and pinning.

Open the **外观** drawer to preview light, dark or system mode. Choose a base tone under **底色** (雾灰, 海湾, 暖砂 or 鸢尾) and a separate accent color. Code blocks use their own high-contrast background in all three modes. The **今天** banner and **专注** timer share a local illustration. Choose **随主题**, **晴山**, **晚霞**, **夜航** or **纯色**. Turn on **紧凑任务列表** for shorter rows without tags or note previews. Small windows prioritize task space over the banner. Enable **减少动态效果** to turn off transitions. **保存** writes the setting to `plan/appearance.json` in the configuration directory.

Open **外观 → 全局背景** to pick or drop a local JPEG, PNG or WebP image up to 32 MiB and 40 megapixels. The background covers the full window and crops around the center as the window resizes. Higher transparency fades the picture. Set it to 100% to hide it. Controls retain a theme tint for contrast. **保留今日和专注页的插画** shows the illustration above the background.

**保存** stores a local PNG copy with its longest edge limited to 2560 pixels next to `appearance.json`. Only rendered pixels are copied. **取消** discards the draft. **移除背景** followed by **保存** removes the managed copy and keeps the original. This preference applies to windows using the same local config directory. If two windows edit appearance at once, cancel and reopen the settings in the second window to load the first window’s changes. Task, memo and Git backups exclude the background.

The app embeds three original landscapes and the smiling check mark in `assets/`. Heading glyphs use a subset of Noto Sans CJK SC Bold under the [SIL Open Font License](assets/heading-OFL.txt). The artwork and headings need no network access.

## Reminders, habits and focus

The sidebar bell opens **通知中心**. Timed tasks send an advance reminder (15 minutes by default) and a second reminder at the deadline if still open. Tasks created after the advance time notify only at the deadline. Use **测试电脑通知** to check desktop banners. A task override of 0 means on time, -1 means muted and `reset_reminder` returns to the profile setting. All-day tasks have an optional local clock time. In **习惯**, enter HH:MM to enable a daily reminder. Checking in or archiving cancels it. Timers, habit settings and the notification inbox use `plan.activity.db`.

Desktop notifications and reminders after window close are enabled by default for this login session. Restart the app after logging in again. To stop the background process, disable **关闭窗口后继续提醒** and save. Do this before replacing or restoring databases or uninstalling. WeChat reminders need separate approval in the paired window. Closing that window with both options enabled keeps only reminders and the disconnect command, with credentials in process memory. The existing Git backup continues to exclude the activity database.

See [提醒与 MCP 使用指南](提醒与MCP.md) for all 44 Linux stdio tools, the HTTP permissions, data locations, delivery behavior, and examples.

## WeChat conversations

Open **微信** in 爽记. The feature stays offline until you request a code. Scan it with your own WeChat account, confirm the ClawBot binding on the phone and enter a mobile verification PIN in 爽记 if prompted. Send the separate six-digit pairing code shown by 爽记 in the ClawBot private chat within three minutes. Do not share either code. Check any warning on the phone about replacing an existing bot.

爽记 forwards paired text messages to the signed-in ChatGPT account using the desktop Codex CLI. This uses Codex quota. The computer and 爽记 must stay online. Ubuntu uses the bundled CLI at `/usr/lib/chatgpt/resources/codex` when present. Otherwise the desktop process needs a compatible `codex` CLI on PATH, signed in with ChatGPT. The WeChat conversation has its own rolling six-turn history in memory. It does not resume other desktop threads. 爽记 access is off unless you select **允许操作爽记** before scanning. Messages are processed by WeChat and OpenAI. Keep sensitive information out of this chat.

With 爽记 access enabled, only the paired private chat can use the desktop profile's task and memo databases. Try **今天**, **明天**, **项目**, **备忘录**, or **查任务 评审**. 爽记 handles the short list commands locally. For natural language, ChatGPT interprets the request and 爽记 performs the supported action. 爽记 sends results directly to the paired WeChat chat and keeps them out of model history. User messages themselves can contain private information. Use **#12** for a record ID or **第一项** for the first item of the last list. Lists show up to 12 tasks or 10 memo titles. Detail replies are abbreviated for WeChat.

Creating, renaming, moving, rescheduling, completing or reopening a task and creating or appending to a memo require a separate **确认** message with the four digits in the preview within three minutes. **取消** discards the preview. The next request supersedes the previous one. If a reply is lost, check 爽记 before retrying. Deletion, arbitrary SQL, shell commands and access to other MCP servers are unavailable.

On Linux, select **允许本机通过爽记主动推送微信** before pairing to let Codex send plain text to the paired owner. This is independent of **允许操作爽记**. Any local process running as your OS user can use this permission without per-message confirmation. Only enable this on a trusted machine. The database directory must belong to you with mode 700. Keep the desktop app running and online. Disconnecting revokes access and stops the local Unix socket. An in-flight request may still arrive.

Use the MCP tool `send_wechat` with `text` (1–1600 characters) and `request_id` (1–96 ASCII letters, digits or `.:_-`). The CLI accepts the same text on stdin with `plan --database PATH --send-wechat REQUEST_ID`. Codex controls scheduling. Use a unique, non-sensitive ID per intended delivery and reuse it for any retries. Only attempted request IDs are recorded in the adjacent `*.push.db`. An uncertain result can mean delivery, so check WeChat before sending again. A positive response indicates WeChat server acceptance.

Send **新对话** to clear 爽记's conversation context, **帮助** for usage or **断开连接** to disconnect. You can also disconnect in the desktop panel. If background WeChat reminders are enabled, closing the window keeps a reminder-only connection. 爽记 keeps no bot token on disk. Manage the WeChat-side authorization on the phone. Reconnect by scanning a new code after restarting 爽记 or changing the login.

The chat adapter implements the [Tencent iLink protocol](https://github.com/Tencent/openclaw-weixin/blob/main/docs/protocol_zh_CN.md) and uses [Codex non-interactive mode](https://developers.openai.com/codex/noninteractive/).

## Data backup

Use **数据备份** in the sidebar to export a JSON file or import a previous export. Import merges projects by name, retains existing records and skips matching copies. Use a fresh profile to recover the contents of a particular snapshot on their own.

Use `plan --import-backup plan-backup.json` to import from the terminal. On Ubuntu, use `(umask 077; plan --export-backup > plan-backup.json)` to export with owner-only file permissions. The JSON contains the full text of task notes and memos.

On Ubuntu, optional Git backup examples are in `backup/` in the source and `/usr/share/doc/plan/examples/` in the DEB. Install the script to `~/.local/bin/` and the units to `~/.config/systemd/user/`. Use a dedicated private personal GitHub repository with SSH access and a `main` checkout at `~/.local/share/plan-git-backup/repository`. Configure `user.name` and `user.email` locally in the backup checkout. Set `PLAN_BACKUP_SLUG` to its `owner/repository` in `~/.config/plan-git-backup/github.conf`. If the network blocks SSH port 22, set `PLAN_BACKUP_SSH_PORT=443` in that file to use GitHub’s SSH endpoint on port 443 with the existing github.com host key. For a DEB installation, set `PLAN_BACKUP_BINARY=/usr/bin/plan` in the same file.

Run `systemctl --user enable --now plan-git-backup.timer` to schedule backups at midnight in Asia/Shanghai, or `systemctl --user start plan-git-backup.service` for an immediate backup. To pause it, disable the timer and stop the service.

Each Git snapshot includes `plan.db`, `plan.memos.db` and `plan-backup.json`. The SQLite snapshots include committed changes still in the WAL. The JSON is generated from those snapshots for readable Git diffs.

For a direct restore, take both SQLite files from the same commit. With 爽记 and its MCP server closed on the destination computer, put both into a new profile directory. Start 爽记 with `--database` and the path to its restored `plan.db`, or use the default data directory for a fresh installation.

## MCP

Select **MCP · Codex · 微信** at the bottom left to open **连接中心**. In compact navigation use the link icon. Green indicates an active connection or listener. The Codex panel reports the CLI login, the `plan` configuration and active stdio sessions separately. You can copy commands for this binary and database. Applying a registration command is a manual step and may replace the existing `plan` entry.

The WeChat indicator turns green after pairing. Amber covers pairing, reconnection and unverified older workers. Windows using the same task database share status via empty files under `<database>.sessions/`. Only locked files count. Linux also checks for older running copies of this program that hold the same database. No chat content, tokens or authentication files are stored in those signals.

### Local HTTP for other native clients

1. Select **只读** (default) or **读写** and click **开启本机 HTTP**. If the port is occupied, enter another port from 1024 through 65535.
2. Copy the Streamable HTTP address (default `http://127.0.0.1:37129/mcp`). Use **复制密钥** for the raw token. Paste it into a trusted client's Bearer token field or set `Authorization: Bearer <token>`. Keep it out of URLs, logs and shared clipboard histories.
3. **关闭 HTTP** or quitting the window that started the listener revokes the token. Closing the settings dialog keeps the service running. Each start generates a fresh key. Other windows can show the port and copy the address. Only the initiating window can copy the key.

HTTP starts disabled and binds to IPv4 loopback only. Browser requests with an Origin header and mismatched Host headers are rejected. The key permits reading tasks, memos, habits, focus history and reminders. **读写** also permits updating that data and project workflows, including deleting tasks and memos. Changes can trigger existing notifications. Direct WeChat pushes, device preferences and backups are excluded from HTTP. The existing stdio service runs independently.

### Stdio

Register the release binary as a local stdio server.

```sh
codex mcp add plan -- "$PWD/target/release/plan" --mcp
```

The server exposes `list_projects`, `list_tasks`, `get_task`, `create_task`, `update_task`, `set_task_completed` and `delete_task`. Set `start_date` or `due_date` to schedule a task. Pass `clear_start_date` or `clear_due_date` to clear one. For concurrent edits, pass the task's `revision` as `expected_revision` when updating. Deletion permanently removes the selected task.

Use `list_memos` to search titles and body text, and `get_memo` to read the full note. Use `create_memo` to add a note and `update_memo` to edit its title or body. Pass `expected_revision` from `get_memo` to catch concurrent edits. The desktop and MCP use the same memo database.
