<p align="center">
  <img src="rust/assets/plan-logo.png" width="76" alt="">
</p>
<h1 align="center">爽记</h1>
<p align="center">把任务、日历和备忘录放在一起，数据保存在自己的电脑上。</p>
<p align="center">
  <a href="https://github.com/jzx-bit/shuangji/releases/latest"><strong>下载 Windows / Ubuntu 版</strong></a> ·
  <a href="#从源码运行">从源码运行</a> ·
  <a href="rust/提醒与MCP.md">提醒与 MCP</a> ·
  <a href="rust/README.md">English guide</a> ·
  <a href="LICENSE">GPL-3.0-or-later</a>
</p>

![爽记桌面版的今日任务、进度与日历](rust/assets/plan-cover.webp)

## 安装桌面版

在[最新发布页](https://github.com/jzx-bit/shuangji/releases/latest)的 **Assets** 中选择对应的安装包。

| 系统 | 安装方式 |
| --- | --- |
| Windows x64 | 下载以 `windows-x64-setup.exe` 结尾的文件，按发布页说明核对校验值后运行，安装到当前用户。 |
| Ubuntu 24.04 amd64 | 下载以 `_amd64.deb` 结尾的文件。以 0.12.1 为例，在下载目录运行 `sudo apt install ./plan_0.12.1_amd64.deb`。 |

升级前请备份数据，在通知设置中关闭「关闭窗口后继续提醒」，保存并退出爽记，同时停止运行中的 `plan --mcp` 进程。升级后可重新开启后台提醒。

## 试试这样安排一天

在快速添加框里输入 `明天下午三点开会 #工作 !1`，核对预览里的日期和时间后按回车。需要改期时，把任务拖到日历的另一天。开会前可以从任务菜单启动专注计时，结束后把结论写进备忘录。

| 想做什么 | 在爽记里怎么做 |
| --- | --- |
| 找回上次的记录 | 按 `Ctrl+K` 搜索任务、项目和备忘录正文 |
| 跟进项目 | 按 `Alt+B` 切换列表与看板，按项目自定义状态 |
| 规划一周 | 在日历里调整日期，在甘特图里拖动任务起止时间 |
| 整理笔记 | 用 Markdown 写清单，按 `Ctrl+Shift+K` 插入代码块 |
| 养成习惯 | 设置每日提醒，直接从通知中心打卡或稍后提醒 |

## 从源码运行

爽记使用 Rust 和 egui，面向 Ubuntu 24.04 和 Windows x64。下面的命令从仓库根目录执行，使用项目打包时的 Rust 1.95.0 工具链。需要先安装 Git、rustup 和系统编译工具。

```sh
git clone https://github.com/jzx-bit/shuangji.git
cd shuangji
rustup toolchain install 1.95.0 --profile minimal
cargo +1.95.0 run --locked --release --manifest-path rust/Cargo.toml
```

也可以单独运行测试。

```sh
cargo +1.95.0 test --locked --manifest-path rust/Cargo.toml
```

为兼容已有安装，程序命令、MCP 服务名和数据目录仍使用 `plan`。Ubuntu 的默认任务库是 `~/.local/share/plan/plan.db`，Windows 是 `%LOCALAPPDATA%\plan\plan.db`。想单独试用，可以在运行命令末尾加上 `-- --database /绝对路径/试用/plan.db`，将任务和备忘录与日常数据分开。

## 数据与可选连接

- **备份**　导出的 JSON 包含任务和备忘录正文。请保存在受信任的位置，使用 Git 备份时另建私有仓库。日常 Git 备份不包含习惯、专注和通知记录。
- **提醒**　关闭窗口后，后台提醒默认继续运行。恢复数据库或卸载前，先在通知设置中关闭这项功能。
- **MCP**　本机 HTTP 服务默认关闭。开启时优先选只读，妥善保管访问密钥。读写权限允许修改和删除记录。
- **微信**　配对后，聊天功能会通过本机 Codex CLI 使用已登录的 ChatGPT 账号，消息会交由微信和 OpenAI 处理，并消耗账号额度。操作任务和主动推送需要另外授权。

详见[提醒与 MCP 使用指南](rust/提醒与MCP.md)和[完整操作说明](rust/README.md)。

## 许可证

代码使用 [GNU GPL v3 或更新版本](LICENSE)。内嵌的 Noto Sans CJK SC 字体子集遵循 [SIL Open Font License 1.1](rust/assets/heading-OFL.txt)。
