//! Platform and window decorator adding zero-allocation two-finger `PinchEvent` synthesis,
//! real Android IME/system-bar insets, clipboard, and URL launching on top of `gpui-mobile`.

use crate::jni_bridge;
use gpui::*;
use gpui_mobile::{
    anyhow,
    oneshot,
    raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle},
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

const MAX_CONTACTS: usize = 8;
const MIN_PINCH_SPAN_PX: f32 = 16.0;

/// Zero-allocation multi-touch filter translating `>= 2` simultaneous contacts into native GPUI
/// [`PinchEvent`]s while passing single-finger contacts directly to GPUI's `TouchGestureRecognizer`.
pub struct PinchFilter {
    contacts: [Option<(TouchId, Point<Pixels>)>; MAX_CONTACTS],
    forwarded: [Option<(TouchId, Point<Pixels>)>; MAX_CONTACTS],
    pinching: bool,
    suppress_until_all_up: bool,
    last_distance: f32,
    last_center: Point<Pixels>,
}

impl PinchFilter {
    pub const fn new() -> Self {
        Self {
            contacts: [None; MAX_CONTACTS],
            forwarded: [None; MAX_CONTACTS],
            pinching: false,
            suppress_until_all_up: false,
            last_distance: 0.0,
            last_center: Point { x: px(0.0), y: px(0.0) },
        }
    }

    pub fn process(
        &mut self,
        input: PlatformInput,
        mut emit: impl FnMut(PlatformInput) -> DispatchEventResult,
    ) -> DispatchEventResult {
        let ev = match input {
            PlatformInput::Touch(ev) => ev,
            // gpui-mobile тоже собирает щипок из тех же касаний. Здесь он свой: знает о своей
            // клавиатуре и отменяет касание первого пальца.
            PlatformInput::Pinch(_) => return DispatchEventResult::default(),
            input => return emit(input),
        };
        // Своя клавиатура берёт каждый палец отдельно, щипка на ней нет.
        if crate::softkeys::touch(&ev) {
            return DispatchEventResult::default();
        }

        self.update_contact(ev.id, ev.phase, ev.position);
        let active = self.active_count();

        if active >= 2 {
            // Cancel any single-finger touch previously forwarded to GPUI so long-press and fling reset cleanly.
            self.cancel_forwarded(&mut emit);
            self.suppress_until_all_up = true;

            if let Some((p0, p1)) = self.first_pair() {
                let center = point((p0.x + p1.x) * 0.5, (p0.y + p1.y) * 0.5);
                let dx = f32::from(p1.x - p0.x);
                let dy = f32::from(p1.y - p0.y);
                let dist = dx.hypot(dy);

                if !self.pinching {
                    self.pinching = true;
                    self.last_distance = dist.max(MIN_PINCH_SPAN_PX);
                    self.last_center = center;
                    let _ = emit(PlatformInput::Pinch(PinchEvent {
                        position: center,
                        delta: 0.0,
                        modifiers: Modifiers::default(),
                        phase: TouchPhase::Started,
                    }));
                } else {
                    // Сдвиг без изменения расстояния тоже нужен: так прокручивают окна программ.
                    let delta = if dist >= MIN_PINCH_SPAN_PX { dist / self.last_distance - 1.0 } else { 0.0 };
                    if delta.abs() > 1e-4 || center != self.last_center {
                        self.last_distance = self.last_distance * (1.0 + delta);
                        self.last_center = center;
                        let _ = emit(PlatformInput::Pinch(PinchEvent {
                            position: center,
                            delta,
                            modifiers: Modifiers::default(),
                            phase: TouchPhase::Moved,
                        }));
                    }
                }
            }
            return DispatchEventResult::default();
        }

        // Fewer than 2 contacts remain.
        if self.pinching {
            self.pinching = false;
            let pos = self
                .first_contact()
                .unwrap_or(ev.position);
            let _ = emit(PlatformInput::Pinch(PinchEvent {
                position: pos,
                delta: 0.0,
                modifiers: Modifiers::default(),
                phase: TouchPhase::Ended,
            }));
        }

        if self.suppress_until_all_up {
            if active == 0 {
                self.suppress_until_all_up = false;
            }
            return DispatchEventResult::default();
        }

        // Normal 1-finger touch: record so we can cancel it if a second finger lands later.
        self.record_forwarded(ev.id, ev.phase, ev.position);
        emit(PlatformInput::Touch(ev))
    }

    fn update_contact(&mut self, id: TouchId, phase: TouchPhase, pos: Point<Pixels>) {
        match phase {
            TouchPhase::Started | TouchPhase::Moved => {
                for slot in &mut self.contacts {
                    if let Some((existing_id, existing_pos)) = slot {
                        if *existing_id == id {
                            *existing_pos = pos;
                            return;
                        }
                    }
                }
                for slot in &mut self.contacts {
                    if slot.is_none() {
                        *slot = Some((id, pos));
                        return;
                    }
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                for slot in &mut self.contacts {
                    if slot.is_some_and(|(existing_id, _)| existing_id == id) {
                        *slot = None;
                    }
                }
            }
        }
    }

    fn record_forwarded(&mut self, id: TouchId, phase: TouchPhase, pos: Point<Pixels>) {
        match phase {
            TouchPhase::Started | TouchPhase::Moved => {
                for slot in &mut self.forwarded {
                    if let Some((existing_id, existing_pos)) = slot {
                        if *existing_id == id {
                            *existing_pos = pos;
                            return;
                        }
                    }
                }
                for slot in &mut self.forwarded {
                    if slot.is_none() {
                        *slot = Some((id, pos));
                        return;
                    }
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                for slot in &mut self.forwarded {
                    if slot.is_some_and(|(existing_id, _)| existing_id == id) {
                        *slot = None;
                    }
                }
            }
        }
    }

    fn cancel_forwarded(&mut self, emit: &mut impl FnMut(PlatformInput) -> DispatchEventResult) {
        for slot in &mut self.forwarded {
            if let Some((id, position)) = slot.take() {
                let _ = emit(PlatformInput::Touch(TouchEvent {
                    id,
                    phase: TouchPhase::Cancelled,
                    position,
                    predicted_position: None,
                    force: None,
                }));
            }
        }
    }

    fn active_count(&self) -> usize {
        self.contacts.iter().filter(|s| s.is_some()).count()
    }

    fn first_contact(&self) -> Option<Point<Pixels>> {
        self.contacts.iter().flatten().next().map(|(_, p)| *p)
    }

    fn first_pair(&self) -> Option<(Point<Pixels>, Point<Pixels>)> {
        let mut iter = self.contacts.iter().flatten().map(|(_, p)| *p);
        let a = iter.next()?;
        let b = iter.next()?;
        Some((a, b))
    }
}

pub struct TerminalPlatform {
    inner: Rc<dyn Platform>,
}

impl TerminalPlatform {
    pub fn wrap(inner: Rc<dyn Platform>) -> Rc<Self> {
        Rc::new(Self { inner })
    }
}

impl Platform for TerminalPlatform {
    fn platform_info(&self) -> PlatformInfo {
        self.inner.platform_info()
    }
    fn background_executor(&self) -> BackgroundExecutor {
        self.inner.background_executor()
    }
    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.foreground_executor()
    }
    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.inner.text_system()
    }
    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        // GPUI's headless TestPlatform has no native event loop.
        #[cfg(test)]
        {
            on_finish_launching();
            crate::rakit_test::after_launch();
        }
        #[cfg(not(test))]
        self.inner.run(on_finish_launching);
    }
    fn quit(&self) {
        self.inner.quit();
    }
    fn set_initial_windowing(&self, request: WindowingRequest) {
        self.inner.set_initial_windowing(request);
    }
    fn request_windowing(&self, request: WindowingRequest) -> Task<anyhow::Result<()>> {
        self.inner.request_windowing(request)
    }
    fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>) {
        self.inner.restart(binary_path, arguments);
    }
    fn activate(&self, ignoring_other_apps: bool) {
        self.inner.activate(ignoring_other_apps);
    }
    fn set_activation_policy(&self, policy: ActivationPolicy) {
        self.inner.set_activation_policy(policy);
    }
    fn hide(&self) {
        self.inner.hide();
    }
    fn hide_other_apps(&self) {
        self.inner.hide_other_apps();
    }
    fn unhide_other_apps(&self) {
        self.inner.unhide_other_apps();
    }
    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.inner.displays()
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.primary_display()
    }
    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_displays_changed(callback);
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.inner.active_window()
    }
    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        self.inner.window_stack()
    }
    fn is_screen_capture_supported(&self) -> bool {
        self.inner.is_screen_capture_supported()
    }
    fn screen_capture_sources(
        &self,
    ) -> oneshot::Receiver<anyhow::Result<Vec<Rc<dyn ScreenCaptureSource>>>> {
        self.inner.screen_capture_sources()
    }
    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> anyhow::Result<Box<dyn PlatformWindow>> {
        let win = self.inner.open_window(handle, options)?;
        Ok(Box::new(TerminalWindow { inner: win }))
    }
    fn window_appearance(&self) -> WindowAppearance {
        self.inner.window_appearance()
    }
    fn set_window_appearance(&self, appearance: Option<WindowAppearance>) {
        self.inner.set_window_appearance(appearance);
    }
    fn button_layout(&self) -> Option<WindowButtonLayout> {
        self.inner.button_layout()
    }
    fn open_url(&self, url: &str) {
        crate::android::open_url(url);
    }
    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.inner.on_open_urls(callback);
    }
    fn register_url_scheme(&self, url: &str) -> Task<Result<()>> {
        self.inner.register_url_scheme(url)
    }
    fn prompt_for_paths(
        &self,
        options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        self.inner.prompt_for_paths(options)
    }
    fn prompt_for_new_path(
        &self,
        directory: &Path,
        suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        self.inner.prompt_for_new_path(directory, suggested_name)
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        self.inner.can_select_mixed_files_and_dirs()
    }
    fn reveal_path(&self, path: &Path) {
        self.inner.reveal_path(path);
    }
    fn open_with_system(&self, path: &Path) {
        self.inner.open_with_system(path);
    }
    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_quit(callback);
    }
    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_reopen(callback);
    }
    fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_sleep(callback);
    }
    fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_wake(callback);
    }
    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.inner.on_app_lifecycle(callback);
    }
    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_memory_warning(callback);
    }
    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        self.inner.gestures()
    }
    fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
        self.inner.set_menus(menus, keymap);
    }
    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        self.inner.get_menus()
    }
    fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap) {
        self.inner.set_dock_menu(menu, keymap);
    }
    fn perform_dock_menu_action(&self, action: usize) {
        self.inner.perform_dock_menu_action(action);
    }
    fn add_recent_document(&self, path: &Path) {
        self.inner.add_recent_document(path);
    }
    fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
        self.inner.on_app_menu_action(callback);
    }
    fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_will_open_app_menu(callback);
    }
    fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        self.inner.on_validate_app_menu_command(callback);
    }
    fn thermal_state(&self) -> ThermalState {
        self.inner.thermal_state()
    }
    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_thermal_state_change(callback);
    }
    fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
        self.inner.prevent_idle_sleep(reason)
    }
    fn power_mode(&self) -> PowerMode {
        self.inner.power_mode()
    }
    fn on_power_mode_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_power_mode_change(callback);
    }
    fn set_app_identity(&self, identifier: &str, name: &str) {
        self.inner.set_app_identity(identifier, name);
    }
    fn show_system_notification(&self, notification: SystemNotification) {
        self.inner.show_system_notification(notification);
    }
    fn dismiss_system_notification(&self, tag: &str) {
        self.inner.dismiss_system_notification(tag);
    }
    fn on_system_notification_response(&self, callback: Box<dyn FnMut(SystemNotificationResponse)>) {
        self.inner.on_system_notification_response(callback);
    }
    fn compositor_name(&self) -> &'static str {
        self.inner.compositor_name()
    }
    fn graphical_environment(&self) -> Option<GraphicalEnvironment> {
        self.inner.graphical_environment()
    }
    fn app_path(&self) -> Result<PathBuf> {
        self.inner.app_path()
    }
    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        self.inner.path_for_auxiliary_executable(name)
    }
    fn set_cursor_style(&self, style: CursorStyle) {
        self.inner.set_cursor_style(style);
    }
    fn hide_cursor_until_mouse_moves(&self) {
        self.inner.hide_cursor_until_mouse_moves();
    }
    fn is_cursor_visible(&self) -> bool {
        self.inner.is_cursor_visible()
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        self.inner.should_auto_hide_scrollbars()
    }
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        let s = crate::android::get_clipboard();
        if s.is_empty() {
            self.inner.read_from_clipboard()
        } else {
            Some(ClipboardItem::new_string(s))
        }
    }
    fn write_to_clipboard(&self, item: ClipboardItem) {
        if let Some(s) = item.text() {
            crate::android::set_clipboard(&s);
        }
        self.inner.write_to_clipboard(item);
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn read_from_primary(&self) -> Option<ClipboardItem> {
        self.inner.read_from_primary()
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn write_to_primary(&self, item: ClipboardItem) {
        self.inner.write_to_primary(item);
    }
    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>> {
        self.inner.write_credentials(url, username, password)
    }
    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        self.inner.read_credentials(url)
    }
    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        self.inner.delete_credentials(url)
    }
    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.inner.keyboard_layout()
    }
    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.inner.keyboard_mapper()
    }
    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_keyboard_layout_change(callback);
    }
}

struct TerminalWindow {
    inner: Box<dyn PlatformWindow>,
}

impl HasWindowHandle for TerminalWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        self.inner.window_handle()
    }
}

impl HasDisplayHandle for TerminalWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.inner.display_handle()
    }
}

impl PlatformWindow for TerminalWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.inner.bounds()
    }
    fn is_maximized(&self) -> bool {
        self.inner.is_maximized()
    }
    fn window_bounds(&self) -> WindowBounds {
        self.inner.window_bounds()
    }
    fn content_size(&self) -> Size<Pixels> {
        self.inner.content_size()
    }
    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        self.inner.visual_viewport_bounds()
    }
    fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_visual_viewport_changed(callback);
    }
    fn prepare_frame(&self) -> bool {
        self.inner.prepare_frame()
    }
    fn resize(&mut self, size: Size<Pixels>) {
        self.inner.resize(size);
    }
    fn scale_factor(&self) -> f32 {
        self.inner.scale_factor()
    }
    fn appearance(&self) -> WindowAppearance {
        self.inner.appearance()
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.display()
    }
    fn mouse_position(&self) -> Point<Pixels> {
        self.inner.mouse_position()
    }
    fn modifiers(&self) -> Modifiers {
        self.inner.modifiers()
    }
    fn capslock(&self) -> Capslock {
        self.inner.capslock()
    }
    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.inner.set_input_handler(input_handler);
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.inner.take_input_handler()
    }
    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.inner.set_text_input_configuration(configuration);
    }
    fn prompt(
        &self,
        level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        self.inner.prompt(level, msg, detail, answers)
    }
    fn activate(&self) {
        self.inner.activate();
    }
    fn request_attention(&self) {
        self.inner.request_attention();
    }
    fn is_active(&self) -> bool {
        self.inner.is_active()
    }
    fn visibility(&self) -> WindowVisibility {
        self.inner.visibility()
    }
    fn is_hovered(&self) -> bool {
        self.inner.is_hovered()
    }
    fn background_appearance(&self) -> WindowBackgroundAppearance {
        self.inner.background_appearance()
    }
    fn set_title(&mut self, title: &str) {
        self.inner.set_title(title);
    }
    fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
        self.inner.set_background_appearance(background_appearance);
    }
    fn minimize(&self) {
        self.inner.minimize();
    }
    fn zoom(&self) {
        self.inner.zoom();
    }
    fn toggle_fullscreen(&self) {
        self.inner.toggle_fullscreen();
    }
    fn is_fullscreen(&self) -> bool {
        self.inner.is_fullscreen()
    }
    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        self.inner.frame_waker()
    }
    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.inner.on_request_frame(callback);
    }
    fn on_input(&self, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        let mut filter = PinchFilter::new();
        self.inner.on_input(Box::new(move |input| {
            filter.process(input, &mut callback)
        }));
    }
    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_active_status_change(callback);
    }
    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.inner.on_visibility_change(callback);
    }
    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_hover_status_change(callback);
    }
    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.inner.on_resize(callback);
    }
    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_moved(callback);
    }
    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_display_changed(callback);
    }
    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_should_close(callback);
    }
    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.inner.on_hit_test_window_control(callback);
    }
    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.inner.on_close(callback);
    }
    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_appearance_changed(callback);
    }
    fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_button_layout_changed(callback);
    }
    fn draw(&self, scene: &Scene) {
        self.inner.draw(scene);
    }
    fn schedule_frame(&self) {
        self.inner.schedule_frame();
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.inner.sprite_atlas()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        self.inner.is_subpixel_rendering_supported()
    }
    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.inner.gpu_specs()
    }
    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.inner.update_ime_position(bounds);
    }
    fn insets(&self) -> WindowInsets {
        let mut ins = self.inner.insets();
        let scale = self.inner.scale_factor().max(0.01);
        let (top_px, bottom_px, ime_px) = jni_bridge::insets_px();
        let top_dp = px(top_px as f32 / scale);
        let bottom_dp = px(bottom_px as f32 / scale);
        let ime_dp = px(ime_px as f32 / scale);
        if top_dp > ins.safe_area.top {
            ins.safe_area.top = top_dp;
        }
        if bottom_dp > ins.safe_area.bottom {
            ins.safe_area.bottom = bottom_dp;
        }
        // Вырез сбоку: телефон повёрнут, а окно занимает и его.
        let [left, right] = jni_bridge::side_insets_px().map(|v| px(v as f32 / scale));
        ins.safe_area.left = ins.safe_area.left.max(left);
        ins.safe_area.right = ins.safe_area.right.max(right);
        // Не наибольшее из двух: gpui-mobile узнаёт о скрытой клавиатуре не всегда.
        ins.ime = Edges { bottom: ime_dp, ..Default::default() };
        ins
    }
    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.inner.on_insets_changed(callback);
    }
    fn set_back_handler(&self, callback: Box<dyn FnMut()>) {
        self.inner.set_back_handler(callback);
    }
    fn set_back_enabled(&self, enabled: bool) {
        self.inner.set_back_enabled(enabled);
    }
    fn show_soft_keyboard(&self) {
        self.inner.show_soft_keyboard();
    }
    fn hide_soft_keyboard(&self) {
        self.inner.hide_soft_keyboard();
    }
    fn text_input_state_changed(&self, change: TextInputStateChange) {
        self.inner.text_input_state_changed(change);
    }
    fn play_system_bell(&self) {
        self.inner.play_system_bell();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(id: u64, phase: TouchPhase, x: f32, y: f32) -> PlatformInput {
        PlatformInput::Touch(TouchEvent {
            id: TouchId(id),
            phase,
            position: point(px(x), px(y)),
            predicted_position: None,
            force: None,
        })
    }

    #[::core::prelude::v1::test]
    fn two_fingers_cancel_first_touch_emit_pinch_and_suppress_trailing_finger() {
        let mut filter = PinchFilter::new();
        let mut out = Vec::new();
        fn send(f: &mut PinchFilter, out: &mut Vec<PlatformInput>, ev: PlatformInput) {
            f.process(ev, |e| {
                out.push(e);
                DispatchEventResult::default()
            });
        }

        send(&mut filter, &mut out, touch(1, TouchPhase::Started, 100.0, 200.0));
        assert_eq!(out.len(), 1);
        assert!(matches!(&out[0], PlatformInput::Touch(t) if t.phase == TouchPhase::Started));

        // Second finger lands 100px away -> cancels touch 1 and starts pinch.
        out.clear();
        send(&mut filter, &mut out, touch(2, TouchPhase::Started, 200.0, 200.0));
        assert!(out.iter().any(|e| matches!(e, PlatformInput::Touch(t) if t.id == TouchId(1) && t.phase == TouchPhase::Cancelled)));
        assert!(out.iter().any(|e| matches!(e, PlatformInput::Pinch(p) if p.phase == TouchPhase::Started)));

        // Spread fingers to 200px -> positive pinch delta (+1.0).
        out.clear();
        send(&mut filter, &mut out, touch(2, TouchPhase::Moved, 300.0, 200.0));
        assert!(out.iter().any(|e| matches!(e, PlatformInput::Pinch(p) if p.phase == TouchPhase::Moved && p.delta > 0.9)));

        // Щипок от самой gpui-mobile по тем же касаниям не удваивает масштаб.
        out.clear();
        let extra = PinchEvent { position: point(px(0.0), px(0.0)), delta: 1.0, modifiers: Modifiers::default(), phase: TouchPhase::Moved };
        send(&mut filter, &mut out, PlatformInput::Pinch(extra));
        assert!(out.is_empty());

        // Оба пальца сдвинуты на одно расстояние: масштаб не меняется, центр меняется.
        out.clear();
        send(&mut filter, &mut out, touch(1, TouchPhase::Moved, 100.0, 180.0));
        send(&mut filter, &mut out, touch(2, TouchPhase::Moved, 300.0, 180.0));
        let zoom: f32 = out.iter().map(|e| if let PlatformInput::Pinch(p) = e { 1.0 + p.delta } else { panic!() }).product();
        assert!(out.len() == 2 && (zoom - 1.0).abs() < 1e-3);
        assert!(matches!(&out[1], PlatformInput::Pinch(p) if p.position == point(px(200.0), px(180.0))));

        // Lift finger 2, move remaining finger 1 -> must NOT leak touch move/tap!
        out.clear();
        send(&mut filter, &mut out, touch(2, TouchPhase::Ended, 300.0, 200.0));
        assert!(out.iter().any(|e| matches!(e, PlatformInput::Pinch(p) if p.phase == TouchPhase::Ended)));
        out.clear();
        send(&mut filter, &mut out, touch(1, TouchPhase::Moved, 120.0, 220.0));
        send(&mut filter, &mut out, touch(1, TouchPhase::Ended, 120.0, 220.0));
        assert!(out.is_empty());

        // Fresh single finger afterwards works normally again.
        send(&mut filter, &mut out, touch(3, TouchPhase::Started, 50.0, 50.0));
        assert_eq!(out.len(), 1);
    }
}
