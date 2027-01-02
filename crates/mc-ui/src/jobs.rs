//! UI ownership of queue runs and request-scoped results.
use crate::state::{AppState, PendingConfirm, StandaloneJob, StreamProbe, UiTaskItem};
use crate::worker::{Export, UiEvent, WorkerBridge, WorkerCommand};
use mc_core::{CollisionPolicy, ConversionTask, TaskState};
use mc_queue::{QueueEvent, SchedulerConfig};
use std::path::PathBuf;
use uuid::Uuid;

impl AppState {
    pub fn check_updates(&mut self, worker: &WorkerBridge, manual: bool) {
        if self.settings.update.checking {
            return;
        }
        self.settings.update.checking = true;
        if manual {
            self.settings.update.error = None;
        }
        worker.send(WorkerCommand::CheckUpdates { manual });
    }

    pub fn dismiss_update(&mut self) {
        if let Some(release) = &self.settings.update.release {
            let state_path = mc_update::StoragePaths::default_paths().update_state_file();
            let mut persisted = mc_update::PersistedUpdateState::load(&state_path);
            persisted.dismiss(&release.tag_name, mc_update::unix_now());
            let _ = persisted.save(&state_path);
        }
        self.settings.update.dismissed = true;
    }

    pub fn download_update(&mut self, worker: &WorkerBridge, url: String, asset_name: String) {
        if self.settings.update.downloading {
            return;
        }
        self.settings.update.downloading = true;
        self.settings.update.error = None;
        worker.send(WorkerCommand::DownloadUpdate { url, asset_name });
    }

    pub fn probe_tools(&mut self, worker: &WorkerBridge) {
        self.probe_tools_inner(worker, false);
    }
    pub fn refresh_tools(&mut self, worker: &WorkerBridge) {
        self.probe_tools_inner(worker, true);
    }
    fn probe_tools_inner(&mut self, worker: &WorkerBridge, force_refresh: bool) {
        let request = Uuid::new_v4();
        self.settings.request = Some(request);
        worker.send(WorkerCommand::ProbeTools {
            request,
            force_refresh,
        });
    }
    pub fn refresh_plugins(&mut self, worker: &WorkerBridge) {
        let request = Uuid::new_v4();
        self.settings.plugin_request = Some(request);
        self.settings.last_plugin_tools = self.settings.saved.tools.clone();
        worker.send(WorkerCommand::ListPlugins {
            request,
            custom_paths: self.settings.plugin_custom_paths(),
        });
    }
    pub fn refresh_shell_menu(&mut self, worker: &WorkerBridge) {
        let request = Uuid::new_v4();
        self.settings.shell_menu_request = Some(request);
        worker.send(WorkerCommand::QueryShellMenu { request });
    }
    pub fn refresh_settings(&mut self, worker: &WorkerBridge) {
        self.settings.needs_settings_refresh = false;
        self.refresh_plugins(worker);
        self.refresh_shell_menu(worker);
    }
    pub fn remove_plugin(&mut self, worker: &WorkerBridge, id: String) {
        if self.settings.plugin_remove_request.is_some() {
            return;
        }
        let request = Uuid::new_v4();
        self.settings.plugin_remove_request = Some(request);
        self.settings.plugin_remove_error = None;
        worker.send(WorkerCommand::RemovePlugin {
            request,
            id,
            custom_paths: self.settings.plugin_custom_paths(),
        });
    }
    pub fn register_shell_menu(&mut self, worker: &WorkerBridge) {
        if self.settings.shell_menu_mutate_request.is_some() {
            return;
        }
        let request = Uuid::new_v4();
        self.settings.shell_menu_mutate_request = Some(request);
        worker.send(WorkerCommand::RegisterShellMenu { request });
    }
    pub fn unregister_shell_menu(&mut self, worker: &WorkerBridge) {
        if self.settings.shell_menu_mutate_request.is_some() {
            return;
        }
        let request = Uuid::new_v4();
        self.settings.shell_menu_mutate_request = Some(request);
        worker.send(WorkerCommand::UnregisterShellMenu { request });
    }
    pub fn request_export(
        &mut self,
        worker: &WorkerBridge,
        input: PathBuf,
        output: PathBuf,
        kind: Export,
    ) {
        if self.exporting.contains_key(&self.view) {
            return;
        }
        if self.settings.collision_policy == CollisionPolicy::Overwrite && output.is_file() {
            self.pending_confirm = Some(PendingConfirm::OverwriteExport {
                view: self.view,
                input,
                output,
                kind,
            });
            return;
        }
        self.export(worker, input, output, kind);
    }

    pub fn export(&mut self, worker: &WorkerBridge, input: PathBuf, output: PathBuf, kind: Export) {
        self.export_for_view(worker, self.view, input, output, kind);
    }

    pub fn export_for_view(
        &mut self,
        worker: &WorkerBridge,
        view: crate::state::AppView,
        input: PathBuf,
        output: PathBuf,
        kind: Export,
    ) {
        if self.exporting.contains_key(&view) {
            return;
        }
        let request = Uuid::new_v4();
        self.exporting.insert(view, request);
        self.exported.remove(&view);
        self.queue.standalone_last.remove(&view);
        worker.send(WorkerCommand::Export {
            view,
            request,
            input,
            output,
            kind,
            policy: self.settings.collision_policy,
        });
    }
    pub fn start_single(&mut self, worker: &WorkerBridge, task: ConversionTask) {
        if self.queue.standalone_active.is_some() {
            return;
        }
        let run = Uuid::new_v4();
        let view = self.view;
        self.exported.remove(&view);
        let item = UiTaskItem {
            id: task.id,
            inputs: task.inputs.clone(),
            output_path: task.output_path.clone(),
            preset_id: task.output.container.clone(),
            state: TaskState::Waiting,
            percent: 0.,
            speed: None,
            eta_secs: None,
            error: None,
            edit: task.edit.clone(),
            source: task.source,
            stream_probe: StreamProbe::Idle,
            standalone: Some(task.clone()),
            saved_tracks: None,
            crop_to_fill: task.crop_to_fill,
            verifying: false,
        };
        self.queue.standalone_last.insert(view, item.clone());
        self.queue.standalone_active = Some(StandaloneJob { run, view, item });
        worker.send(WorkerCommand::RunStandalone {
            run,
            task: Box::new(task),
            config: SchedulerConfig {
                max_concurrency: 1,
                collision_policy: self.settings.collision_policy,
                post_action: self.settings.post_action,
                min_free_space_mb: self.settings.min_free_space_mb,
                pause_on_low_disk_space: self.settings.pause_on_low_disk_space,
                ..Default::default()
            },
            caps: self.settings.hw_caps.clone().unwrap_or_default(),
        });
    }
    pub fn cancel_standalone(&mut self, worker: &WorkerBridge) {
        if let Some(slot) = &mut self.queue.standalone_active {
            if matches!(
                slot.item.state,
                TaskState::Running | TaskState::Waiting | TaskState::Paused
            ) {
                slot.item.state = TaskState::Cancelling;
                self.queue
                    .standalone_last
                    .insert(slot.view, slot.item.clone());
                worker.send(WorkerCommand::CancelStandalone(slot.run));
            }
        }
    }
    pub fn start(&mut self, worker: &WorkerBridge, tasks: Vec<ConversionTask>) {
        if self.queue.run.is_some() || tasks.is_empty() {
            return;
        }
        let run = Uuid::new_v4();
        self.queue.run = Some(run);
        self.queue.summary = None;
        for t in self
            .tasks
            .iter_mut()
            .filter(|t| tasks.iter().any(|job| job.id == t.id))
        {
            t.state = TaskState::Waiting;
            t.error = None;
            t.percent = 0.;
            t.speed = None;
            t.eta_secs = None;
            t.verifying = false;
        }
        self.queue.invalidate_all();
        worker.send(WorkerCommand::RunBatch {
            run,
            tasks,
            config: SchedulerConfig {
                max_concurrency: self.settings.max_concurrency,
                collision_policy: self.settings.collision_policy,
                post_action: self.settings.post_action,
                min_free_space_mb: self.settings.min_free_space_mb,
                pause_on_low_disk_space: self.settings.pause_on_low_disk_space,
                ..Default::default()
            },
            caps: self.settings.hw_caps.clone().unwrap_or_default(),
        });
    }
    pub fn cancel(&mut self, worker: &WorkerBridge, id: Uuid, remove: bool) {
        if let Some(t) = self.tasks.iter_mut().find(|t| {
            t.id == id
                && matches!(
                    t.state,
                    TaskState::Running | TaskState::Waiting | TaskState::Paused
                )
        }) {
            if remove {
                self.queue.removing.insert(id);
            }
            t.state = TaskState::Cancelling;
            self.queue.invalidate_all();
            worker.send(WorkerCommand::CancelTask(id));
        }
    }
    fn update_row(&mut self, id: Uuid, state: TaskState, error: Option<String>) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            if t.state == TaskState::Idle
                || t.state.is_terminal()
                || (t.state == TaskState::Cancelling && !state.is_terminal())
            {
                return;
            }
            t.state = state;
            t.error = error;
            t.verifying = false;
            if state == TaskState::Finished {
                t.percent = 100.;
            }
            if state.is_terminal() {
                t.speed = None;
                t.eta_secs = None;
                if self.queue.removing.remove(&id) {
                    self.remove_matching(|t| t.id == id);
                }
            }
            self.queue.invalidate_all();
        }
    }
    pub fn receive(&mut self, event: UiEvent) {
        use UiEvent::*;
        let l = self.settings.lang;
        match event {
            Queue(run, ev) if self.queue.run == Some(run) => match ev {
                QueueEvent::OutputPath { task_id, path } => {
                    if let Some(t) = self.tasks.iter_mut().find(|t| {
                        t.id == task_id && t.state != TaskState::Idle && !t.state.is_terminal()
                    }) {
                        t.output_path = path;
                        self.queue.invalidate_all();
                    }
                }
                QueueEvent::StateChanged {
                    task_id,
                    state,
                    error,
                } => self.update_row(task_id, state, error),
                QueueEvent::Progress(p) => {
                    if let Some(t) = self
                        .tasks
                        .iter_mut()
                        .find(|t| t.id == p.task_id && t.state == TaskState::Running)
                    {
                        t.verifying = false;
                        t.percent = p.percent.min(99.);
                        t.speed = p.speed;
                        t.eta_secs = p.eta_secs;
                    }
                }
                QueueEvent::Verifying { task_id } => {
                    if let Some(t) = self
                        .tasks
                        .iter_mut()
                        .find(|t| t.id == task_id && t.state == TaskState::Running)
                    {
                        t.verifying = true;
                        self.queue.invalidate_all();
                    }
                }
                QueueEvent::RetryingSoftware { task_id, .. } => {
                    if let Some(t) = self
                        .tasks
                        .iter_mut()
                        .find(|t| t.id == task_id && t.state == TaskState::Running)
                    {
                        t.verifying = false;
                        t.percent = 0.;
                        t.speed = None;
                        t.eta_secs = None;
                    }
                }
                QueueEvent::LowDiskSpace {
                    available_mb,
                    required_mb,
                    ..
                } => {
                    self.queue_paused = true;
                    self.status_message = l
                        .text(
                            &format!(
                                "磁盘空间不足（剩余 {available_mb} MiB < 阈值 {required_mb} MiB），已自动暂停队列。"
                            ),
                            &format!(
                                "Low disk space ({available_mb} MiB free < {required_mb} MiB required); queue paused."
                            ),
                        )
                        .into();
                    self.queue.invalidate_all();
                }
                QueueEvent::BatchCompleted { .. } => {}
            },
            BatchEnded(run, jobs) if self.queue.run == Some(run) => {
                let mut totals = [0; 4];
                for job in jobs {
                    let index = match job.state {
                        TaskState::Finished => 0,
                        TaskState::Skipped => 2,
                        TaskState::Cancelled => 3,
                        _ => 1,
                    };
                    totals[index] += 1;
                    if let Some(t) = self.tasks.iter_mut().find(|t| {
                        t.id == job.id
                            && t.state != TaskState::Idle
                            && (!t.state.is_terminal() || t.state == job.state)
                    }) {
                        t.output_path = job.output_path;
                    }
                    if job.state.is_terminal() {
                        self.update_row(job.id, job.state, job.last_error);
                    } else {
                        self.update_row(job.id, TaskState::Failed, Some("worker stopped".into()));
                    }
                }
                self.queue.run = None;
                self.queue_paused = false;
                self.queue.summary = Some(totals);
                if self.queue.clearing {
                    self.remove_matching(|_| true);
                    self.queue.clearing = false;
                    self.queue.summary = None;
                }
                self.queue.invalidate_all();
            }
            Standalone(run, ev)
                if self
                    .queue
                    .standalone_active
                    .as_ref()
                    .is_some_and(|s| s.run == run) =>
            {
                if let Some(slot) = &mut self.queue.standalone_active {
                    let t = &mut slot.item;
                    match ev {
                        QueueEvent::OutputPath { task_id, path } if t.id == task_id => {
                            if t.state != TaskState::Idle && !t.state.is_terminal() {
                                t.output_path = path;
                            }
                        }
                        QueueEvent::StateChanged {
                            task_id,
                            state,
                            error,
                        } if t.id == task_id => {
                            if !(t.state == TaskState::Idle
                                || t.state.is_terminal()
                                || (t.state == TaskState::Cancelling && !state.is_terminal()))
                            {
                                t.state = state;
                                t.error = error;
                                t.verifying = false;
                                if state == TaskState::Finished {
                                    t.percent = 100.;
                                }
                                if state.is_terminal() {
                                    t.speed = None;
                                    t.eta_secs = None;
                                }
                            }
                        }
                        QueueEvent::Progress(p)
                            if t.id == p.task_id && t.state == TaskState::Running =>
                        {
                            t.verifying = false;
                            t.percent = p.percent.min(99.);
                            t.speed = p.speed;
                            t.eta_secs = p.eta_secs;
                        }
                        QueueEvent::Verifying { task_id }
                            if t.id == task_id && t.state == TaskState::Running =>
                        {
                            t.verifying = true;
                        }
                        QueueEvent::RetryingSoftware { task_id, .. }
                            if t.id == task_id && t.state == TaskState::Running =>
                        {
                            t.verifying = false;
                            t.percent = 0.;
                            t.speed = None;
                            t.eta_secs = None;
                        }
                        _ => {}
                    }
                    self.queue
                        .standalone_last
                        .insert(slot.view, slot.item.clone());
                }
            }
            StandaloneEnded(run, job)
                if self
                    .queue
                    .standalone_active
                    .as_ref()
                    .is_some_and(|s| s.run == run) =>
            {
                if let Some(mut slot) = self.queue.standalone_active.take() {
                    slot.item.output_path = job.output_path;
                    let final_state = if job.state.is_terminal() {
                        job.state
                    } else {
                        TaskState::Failed
                    };
                    let final_err = if job.state.is_terminal() {
                        job.last_error
                    } else {
                        Some("worker stopped".into())
                    };
                    if !slot.item.state.is_terminal() {
                        slot.item.state = final_state;
                        slot.item.error = final_err;
                    }
                    if slot.item.state == TaskState::Finished {
                        slot.item.percent = 100.;
                    }
                    slot.item.verifying = false;
                    slot.item.speed = None;
                    slot.item.eta_secs = None;
                    self.queue.standalone_last.insert(slot.view, slot.item);
                }
            }
            StreamsProbed { request, result } => self.finish_stream_probe(request, result),
            MetadataLoaded(id, input, result) => self.metadata.finish(id, input, result),
            Exported(view, id, result) if self.exporting.get(&view) == Some(&id) => {
                self.exporting.remove(&view);
                self.exported.insert(view, result);
            }
            Image(id, input, result) => {
                if let Some(row) = self
                    .images
                    .inputs
                    .iter_mut()
                    .find(|r| r.id == id && r.input == input)
                {
                    row.result = Some(result);
                    row.pending = false;
                    self.images.invalidate_cache();
                }
            }
            ImagesEnded(result) => {
                self.images.busy = false;
                self.images.error = result.err();
                for row in &mut self.images.inputs {
                    row.pending = false;
                }
                self.images.invalidate_cache();
            }
            ToolsProbed(id, caps, tools) if self.settings.request == Some(id) => {
                self.settings.request = None;
                self.settings.hw_caps = Some(caps);
                self.settings.tools_status = tools;
            }
            UpdateResult { result, manual } => {
                self.settings.update.checking = false;
                if manual {
                    self.settings.update.manual_checked = true;
                }
                match result {
                    Ok((release, newer)) => {
                        let state_path =
                            mc_update::StoragePaths::default_paths().update_state_file();
                        let persisted = mc_update::PersistedUpdateState::load(&state_path);
                        let is_dismissed = !manual
                            && persisted.is_dismissed(&release.tag_name, mc_update::unix_now());
                        self.settings.update.release = Some(release);
                        self.settings.update.newer = newer;
                        self.settings.update.dismissed = is_dismissed;
                        self.settings.update.error = None;
                    }
                    Err(err) => {
                        if manual {
                            self.settings.update.error = Some(err);
                        }
                    }
                }
            }
            UpdateDownloaded(res) => {
                self.settings.update.downloading = false;
                match res {
                    Ok(path) => {
                        self.settings.update.downloaded_path = Some(path);
                        self.settings.update.error = None;
                    }
                    Err(err) => {
                        self.settings.update.error = Some(err);
                    }
                }
            }
            PluginInstalled {
                result,
                plugins_dir,
                statuses,
            } => {
                if !plugins_dir.as_os_str().is_empty() {
                    self.settings.plugins_dir = plugins_dir;
                }
                self.settings.plugin_statuses = statuses;
                self.settings.plugin_request = None;
                self.settings.plugin_remove_error = None;
                self.status_message = match result {
                    Ok(path) => format!("{}: {path}", l.text("插件已安装", "Plugin installed")),
                    Err(e) => format!(
                        "{}: {e}",
                        l.text("无法安装，请检查文件", "Check the plugin file")
                    ),
                };
            }
            PluginsListed {
                request,
                plugins_dir,
                statuses,
            } if self.settings.plugin_request == Some(request) => {
                self.settings.plugin_request = None;
                if !plugins_dir.as_os_str().is_empty() {
                    self.settings.plugins_dir = plugins_dir;
                }
                self.settings.plugin_statuses = statuses;
            }
            PluginRemoved {
                request,
                result,
                plugins_dir,
                statuses,
            } if self.settings.plugin_remove_request == Some(request) => {
                self.settings.plugin_remove_request = None;
                self.settings.plugin_request = None;
                if !plugins_dir.as_os_str().is_empty() {
                    self.settings.plugins_dir = plugins_dir;
                }
                self.settings.plugin_statuses = statuses;
                match result {
                    Ok(_) => {
                        self.settings.plugin_remove_error = None;
                    }
                    Err(e) => {
                        let msg = format!(
                            "{}: {e}",
                            l.text(
                                "卸载插件失败，请检查权限",
                                "Cannot remove plugin. Check permissions"
                            )
                        );
                        self.settings.plugin_remove_error = Some(msg.clone());
                        self.status_message = msg;
                    }
                }
            }
            ShellMenuQueried {
                request,
                registered,
            } if self.settings.shell_menu_request == Some(request) => {
                self.settings.shell_menu_request = None;
                self.settings.shell_menu_registered = registered;
            }
            ShellMenuRegistered {
                request,
                result,
                registered,
            } if self.settings.shell_menu_mutate_request == Some(request) => {
                self.settings.shell_menu_mutate_request = None;
                self.settings.shell_menu_request = None;
                self.settings.shell_menu_registered = registered;
                self.status_message = match result {
                    Ok(n) => l
                        .text(
                            &format!("已为 {n} 种扩展名注册右键菜单。"),
                            &format!("Registered context menu for {n} extensions."),
                        )
                        .into(),
                    Err(e) => format!(
                        "{}: {e}",
                        l.text(
                            "注册右键菜单失败，请检查权限",
                            "Cannot register the context menu. Check permissions"
                        )
                    ),
                };
            }
            ShellMenuUnregistered {
                request,
                result,
                registered,
            } if self.settings.shell_menu_mutate_request == Some(request) => {
                self.settings.shell_menu_mutate_request = None;
                self.settings.shell_menu_request = None;
                self.settings.shell_menu_registered = registered;
                self.status_message = match result {
                    Ok(n) => l
                        .text(
                            &format!("已为 {n} 种扩展名移除右键菜单。"),
                            &format!("Removed context menu from {n} extensions."),
                        )
                        .into(),
                    Err(e) => format!(
                        "{}: {e}",
                        l.text(
                            "移除右键菜单失败，请检查权限",
                            "Cannot remove the context menu. Check permissions"
                        )
                    ),
                };
            }
            _ => {}
        }
    }
}
