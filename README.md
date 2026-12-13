deskPlugin

Windows 11 任务栏双面板插件，集成左侧 AI 额度与系统状态监控，以及右侧聚焦时间统计与大号实时系统时钟。

主要功能

左侧面板嵌入任务栏左侧，显示网速、内存占用、C 盘空间、记忆路由、Codex 与 Antigravity 额度及重置时间，并支持低额度提醒与自动恢复。

右侧面板嵌入任务栏右侧，按当前屏幕真实可见注意力窗口实时统计工作、娱乐（Bilibili 与抖音）和其他三类时长，提供开始上班、开始吃饭、立即下班按钮、轮次日志归档、按自然周（周一至周日）离线堆叠柱状统计网页，以及大号实时系统时钟。

构建前准备

在编译前，将 source/agy-oauth-client.example.json 复制为 source/agy-oauth-client.json，并填入实际的 OAuth client_id 与 client_secret。该文件已被加入 .gitignore，不会上传到 Git 仓库。

编译与运行

进入 source 目录执行 cargo test -- --test-threads=1 运行测试，执行 cargo build --release 编译发布版。将生成的 codex-usage.exe 放入 bin 目录后，运行根目录的 Start-Panels.ps1 启动守护进程 Watch-Panels.ps1。

数据与规则目录

运行时的设置、聚焦规则 focus-rules.json、轮次日志 focus-log.txt、focus-sessions.jsonl 与周报网页 focus-dashboard.html 均存放在本地 data 目录，同样已被 .gitignore 忽略。
