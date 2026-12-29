# 跨 Crate SRP 与 DRY 审计报告（Before / After Refactor）

> 审计角色：`spec-auditor`（只读源代码审查）  
> 审计范围：`crates/mc-core`、`crates/mc-presets`、`crates/mc-ffmpeg`、`crates/mc-media-tools`、`crates/mc-queue`、`crates/mc-plugins`、`crates/mc-update`、`crates/mc-cli`、`crates/mc-ui`  
> 度量方式：对 `crates/**/*.rs` 全量统计物理行数（含注释与单元测试），并检索跨 crate 重复实现。

---

## 1. 重构前后规模对比（Before vs. After）

| Crate | 重构前文件数 | 重构前单文件最大行数 | 重构前总行数 | 重构后文件数 | 重构后单文件最大行数 | 重构后总行数 | 入口文件变化 |
|---|---:|---:|---:|---:|---:|---:|---|
| `mc-core` | 1 | 906 | 906 | 5 | 348 (`edit.rs`) | 952 | `lib.rs`: 906 -> **25** |
| `mc-presets` | 1 | 1,182 | 1,182 | 5 | 454 (`validator.rs`) | 1,124 | `lib.rs`: 1,182 -> **12** |
| `mc-ffmpeg` | 1 | 1,672 | 1,672 | 9 | 346 (`args.rs`) | 1,759 | `lib.rs`: 1,672 -> **29** |
| `mc-media-tools` | 1 | 1,273 | 1,273 | 9 | 315 (`image_tools.rs`) | 1,338 | `lib.rs`: 1,273 -> **35** |
| `mc-queue` | 1 | 1,118 | 1,118 | 8 | 628 (`scheduler.rs`) | 1,149 | `lib.rs`: 1,118 -> **273** (含 5 单测) |
| `mc-plugins` | 2 | 641 | 826 | 7 | 225 (`installer.rs`) | 930 | `lib.rs`: 641 -> **213** (含 façade/测试) |
| `mc-update` | 5 | 302 | 971 | 5 | 302 (`manifest.rs`) | 971 | 无变动（已模块化） |
| `mc-cli` | 1 | 883 | 883 | 9 | 405 (`args.rs`) | 917 | `main.rs`: 883 -> **71** |
| `mc-ui` | 6 | 1,236 (`views.rs`) | 3,012 | 14 | 597 (`state.rs`) | 3,061 | `views.rs`: 1,236 -> `views/` (9 文件，最大 **268**) |
| **合计** | **19** | **1,672** | **11,843** | **71** | **628** | **12,201** | 全部 8 个前单体文件均已拆分 |

- 8 个原巨型单文件（641–1,672 行）均已拆分为职责单一的子模块，入口 `lib.rs`/`main.rs` 精简至 12–273 行，且通过 `pub use` 保持公开 API 向后兼容。
- `mc-ui/src/views.rs` 中重复的卡片 `egui::Frame` 构造、路径选择行、状态徽章已收口至 `views/mod.rs`（`bar_frame`、`card_frame`、`card_frame_styled`、`accent_button`、`path_picker_row`、`status_badge`）。
- `mc-ffmpeg` 内部分散的 `Command` 参数构建、kbps 解析及双 `tokio::select!` 循环已收口至 `args.rs::{push_kv, push_common_maps}`、`probe.rs::parse_kbps` 和 `runner.rs`。
- `mc-media-tools` 内部重复的 FFmpeg 基础参数与可选工具解析已收口至 `exec.rs::{ffmpeg_base_args, resolve_optional_tool}`。
- `mc-queue` 内部重复的状态变更与事件发射已收口至 `scheduler.rs::{emit_state, set_state_and_emit, fail_task, signal_cancel, batch_transition}`。
- `mc-cli` 内部重复的参数校验/数值解析/进度打印已收口至 `args.rs::{require_arg, parse_opt, parse_dimension}` 和 `commands/mod.rs::print_progress`。
- `mc-plugins` 已直接复用 `mc_update::TransactionalFileSaver::{read_object, write_object}`（`registry.rs`）和 `mc_update::unix_now()`（`installer.rs`），消除了与 `mc-update` 的两处重复实现。

---

## 2. 重构后仍存在的跨 Crate DRY 项与建议归属

以下重复项因本次重构严格限定各 owner 仅修改本 crate（不改动依赖图与 `Cargo.toml`），目前仍保留在各自 crate 内；后续如需统一收敛，按无环依赖原则推荐归属如下：

| 重复逻辑 | 当前位置（实测） | 推荐统一归属（无环） | 收益与说明 |
|---|---|---|---|
| **OS 打开文件夹** | `crates/mc-queue/src/os.rs:4,10` (`open_folder`)<br>`crates/mc-ui/src/views/mod.rs:214` (`open_folder_in_os`) | `mc-core::os::open_folder(dir: &Path) -> io::Result<()>` | `mc-queue` 与 `mc-ui` 均已依赖 `mc-core`；统一后消除两处平台 `#[cfg]` 分支（`explorer.exe`/`open`/`xdg-open`）。 |
| **`PATH` 可执行文件查找** | `crates/mc-media-tools/src/discovery.rs:38,42` (`find_tool_in_path`, `find_tool_in_path_var`)<br>`crates/mc-plugins/src/resolver.rs:94` (`find_in_path`) | `mc-core::os::find_in_path` / `find_in_path_var` | `mc-media-tools` 支持 `PATHEXT` 与测试注入 `path_var`；将其上提到 `mc-core` 后，`mc-plugins` 可直接复用并获得完整 Windows `PATHEXT` 行为。 |
| **原子临时文件写入** | `crates/mc-update/src/storage.rs:128,151` (`TransactionalFileSaver`)<br>`crates/mc-queue/src/persistence.rs:35` (`path.with_extension("json.tmp")`)<br>`crates/mc-presets/src/catalog.rs` (`write_with_parents`，直写非原子)<br>`crates/mc-ffmpeg/src/hw_caps.rs` (`load_or_probe_hw_caps`，直写非原子) | `mc-core::fs_util`（或由各 crate 依赖 `mc-update::TransactionalFileSaver`） | 当前仅 `mc-update` 与 `mc-plugins` 具备 `sync_all` + Windows rename 重试退避；`mc-queue` 为简化版 `.json.tmp` 无 `sync_all`；`mc-presets`/`mc-ffmpeg` 仍为直接覆写。 |
| **时间戳 / 唯一临时文件名** | `crates/mc-media-tools/src/exec.rs:47` (`unique_temp_path`)<br>`crates/mc-plugins/src/installer.rs:15,23` (`timestamp_millis`, `temp_entry_path`)<br>`crates/mc-update/src/state.rs:37` (`unix_now`) | `mc-core::fs_util` 或 `mc-update`（已提供 `unix_now`） | 仅几行辅助逻辑，收益较低；若将来上提 `fs_util` 可一并收敛。 |
| **子进程 spawn / exit / stderr 包装** | `crates/mc-ffmpeg/src/probe.rs`、`hw_caps.rs`、`runner.rs`<br>`crates/mc-media-tools/src/exec.rs:run_command`<br>`crates/mc-plugins/src/installer.rs` (`curl`, `powershell`, `unzip`) | 保留各 crate 本地 error 映射，可选抽取轻量同步/异步 helper | `mc-ffmpeg` 需要流式 `-progress pipe:1` 与 `q\n` 优雅取消，`mc-media-tools` 仅需收集 output；语义差异明显，强行抽象会增加耦合。 |

---

## 3. 各 Crate 单元测试回归结果（来自各 owner 实测报告）

全部 7 位 owner 均报告 `0 warnings` 通过：
- `mc-core`：`8 passed; 0 failed`（#72）
- `mc-presets`：`4 passed; 0 failed`（#72）
- `mc-ffmpeg`：`12 passed; 0 failed`（#73）
- `mc-media-tools`：`12 passed; 0 failed`（#70）
- `mc-queue`：`5 passed; 0 failed`（#69）
- `mc-plugins`：`3 passed; 0 failed`（#67）
- `mc-update`：`9 passed; 0 failed`（#67）
- `mc-cli`：`4 passed; 0 failed`（#68）
- `mc-ui`：`10 passed; 0 failed`（#71）
- **合计：67 passed; 0 failed**

---

## 4. 审计结论

- **SRP 评估**：已达成。原 8 个巨型单文件全部完成按职责拆分，无超 650 行的单一文件（`mc-queue/src/scheduler.rs` 628L 与 `mc-ui/src/state.rs` 597L 内聚度高，无需强拆）。
- **DRY 评估**：各 crate 内部重复已基本消除；跨 crate 剩余 3 项高价值公共能力（`open_folder`、`find_in_path`、`TransactionalFileSaver` 原子写）已明确无环依赖收敛路径，可作为后续迭代优化项执行。
