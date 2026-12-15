package wlcomp;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.PointerIcon;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowManager;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import com.termux.mod.ModScreen;
import com.termux.mod.macros.MacroPanel;
import com.termux.mod.macros.MacroRunner;
import godui.Ui;
import java.io.File;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/** Window of the god-termux Wayland compositor: GTK/Qt programs (or a whole desktop, see xfce-wl) are shown here, composed on the GPU through EGL. */
public class WlScreen implements ModScreen, WlSettingsUi.Host {
    static { System.loadLibrary("wlcomp"); }
    static native void nativeSurface(Surface s, String runtimeDir, int w, int h, int scale);
    static native void nativeResize(int w, int h);
    static native void nativeRefresh(int millihertz);
    static native void nativeScale(int scale);
    static native void nativeStop();
    static native boolean nativeRunning();
    static native int nativeWindows();
    static native void nativeMotion(float x, float y);
    static native void nativeButton(int button, int pressed);
    static native void nativeAxis(float dy);
    static native void nativeKey(int evdev, int pressed);
    static native void nativeChar(int c);
    static native void nativeCycle();

    private Activity act; private Ui ui; private WlPrefs p; private final Handler handler = new Handler(Looper.getMainLooper());
    private FrameLayout root, stage, box; private WlView view; private CursorView cursor; private View menuBtn; private IconView[] quick = new IconView[8]; private static final int STRIP_DP = 46;
    private TextView hint, zoomChip, keyItem, macroItem, lensItem; private LinearLayout keybar, padButtons, menuCard, bottomBar; private ScrollView menuWrap;
    private View macroBarView; private MacroPanel macroPanel; private final List<View> keyRows = new ArrayList<>();
    private View scrim, settingsView;
    private boolean quit, warnedNonAscii; private TextView modeItem;
    private static final int[] MOD_EV = {29, 56, 42, 125};
    private final int[] modState = new int[4]; private final TextView[] modBtn = new TextView[4];   // 0 off, 1 latched for one key, 2 locked
    private float zoom = 1f, panX, panY, lastVX = -1, lastVY = -1, lastTouchSX = -1, lastTouchSY = -1;
    private boolean imeVis; private int imeBottom; private android.view.WindowInsets lastIns; private Object magnifier;
    private int surfW, surfH, curScale = 2, lastSentScale = -1; private int lastBoxW = -1, lastBoxH = -1, lastSurfW = -1, lastSurfH = -1;

    // ------------------------------------------------------------------------------------------------ setup
    @Override public void onCreate(Activity a, Bundle b) {
        act = a; ui = new Ui(a); p = new WlPrefs(a);
        root = new FrameLayout(a); root.setBackgroundColor(Color.BLACK);
        stage = new FrameLayout(a); root.addView(stage, new FrameLayout.LayoutParams(-1, -1));
        box = new FrameLayout(a); stage.addView(box, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
        view = new WlView(a); box.addView(view, new FrameLayout.LayoutParams(-1, -1));
        cursor = new CursorView(a); cursor.setVisibility(View.GONE); box.addView(cursor, new FrameLayout.LayoutParams(-1, -1));
        stage.addOnLayoutChangeListener(new View.OnLayoutChangeListener() { public void onLayoutChange(View v, int l, int t, int r, int bt, int ol, int ot, int or, int ob) {
            if (r - l != or - ol || bt - t != ob - ot) layoutStage(); } });

        hint = ui.label("Wayland-композитор готов\n\nЗапустите программу в Termux:\n  wlrun xfce4-terminal\nили весь рабочий стол:\n  xfce-wl", 15, 0xFFB0B6C0, false);
        hint.setGravity(Gravity.CENTER); hint.setPadding(ui.dp(24), 0, ui.dp(24), 0); hint.setClickable(false);
        root.addView(hint, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));

        zoomChip = ui.label("", 14, 0xFFFFFFFF, true); zoomChip.setGravity(Gravity.CENTER); zoomChip.setPadding(ui.dp(14), ui.dp(6), ui.dp(14), ui.dp(6));
        zoomChip.setBackground(ui.rect(0xCC101318, 18, 0x55FFFFFF)); zoomChip.setVisibility(View.GONE);
        zoomChip.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { resetZoom(); } });
        FrameLayout.LayoutParams zc = new FrameLayout.LayoutParams(-2, -2, Gravity.TOP | Gravity.CENTER_HORIZONTAL); zc.topMargin = ui.dp(12); root.addView(zoomChip, zc);

        bottomBar = new LinearLayout(a); bottomBar.setOrientation(LinearLayout.VERTICAL);
        padButtons = new LinearLayout(a); padButtons.setOrientation(LinearLayout.HORIZONTAL); padButtons.setVisibility(View.GONE);
        padButtons.addView(holdBtn("ЛКМ", 0)); padButtons.addView(holdBtn("СКМ", 2)); padButtons.addView(holdBtn("ПКМ", 1)); padButtons.addView(scrollBtn("▲", -1)); padButtons.addView(scrollBtn("▼", 1));
        LinearLayout.LayoutParams pb = new LinearLayout.LayoutParams(-1, ui.dp(38)); pb.setMargins(ui.dp(8), ui.dp(2), ui.dp(8), ui.dp(2)); bottomBar.addView(padButtons, pb);
        try {
            macroPanel = new MacroPanel(a, new WlSink(), true); macroBarView = macroPanel.createBar(); macroBarView.setBackgroundColor(0xE61A1C21); macroBarView.setVisibility(View.GONE);
            bottomBar.addView(macroBarView, new LinearLayout.LayoutParams(-1, ui.dp(88)));
        } catch (Throwable t) { macroPanel = null; macroBarView = null; }

        keybar = new LinearLayout(a); keybar.setOrientation(LinearLayout.VERTICAL); keybar.setBackgroundColor(0xE61A1C21); keybar.setVisibility(View.GONE);
        buildKeyRows(); bottomBar.addView(keybar, new LinearLayout.LayoutParams(-1, -2));
        root.addView(bottomBar, new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM));
        bottomBar.addOnLayoutChangeListener(new View.OnLayoutChangeListener() { public void onLayoutChange(View v, int l, int t, int r, int b, int ol, int ot, int or, int ob) {
            if (b - t != ob - ot) applyBarInset(); } });
        if (Build.VERSION.SDK_INT >= 30) root.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() { public android.view.WindowInsets onApplyWindowInsets(View v, android.view.WindowInsets ins) {
            try {
                lastIns = ins; applyEdges();
                boolean vis = ins.isVisible(android.view.WindowInsets.Type.ime()); imeBottom = vis ? ins.getInsets(android.view.WindowInsets.Type.ime()).bottom : 0;
                if (vis != imeVis) { imeVis = vis; kbShown = vis; applyChrome(); }
                placeBottom();
            } catch (Throwable ignored) {}
            return ins; } });

        buildMenu();
        settingsView = new WlSettingsUi(a, ui, p, this).build(); settingsView.setVisibility(View.GONE);
        root.addView(settingsView, new FrameLayout.LayoutParams(-1, -1));
        a.setContentView(root);
        applyDisplay(); applyPointer(); applyChrome();
        handler.post(poll);
        if (a.getIntent().getBooleanExtra("settings", false)) root.post(new Runnable() { public void run() { openSettings(); } });
    }

    private final Runnable poll = new Runnable() { @Override public void run() {
        hint.setVisibility(nativeRunning() && nativeWindows() > 0 ? View.GONE : View.VISIBLE); handler.postDelayed(this, 500); } };

    // ------------------------------------------------------------------------------------------------ display
    /** Orientation, system bars, keep-screen-on, and the picture size (native / scaled / exact resolution). */
    @Override public void applyDisplay() {
        act.setRequestedOrientation(p.orient == 1 ? ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE : p.orient == 2 ? ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT : ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
        WindowManager.LayoutParams lp = act.getWindow().getAttributes();
        if (Build.VERSION.SDK_INT >= 28) lp.layoutInDisplayCutoutMode = p.cutout ? (Build.VERSION.SDK_INT >= 30 ? 3 /* ALWAYS: also the long edges in landscape */ : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES) : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT;
        lp.preferredDisplayModeId = 0; lp.preferredRefreshRate = 0;
        if (p.fps > 0) try {
            android.view.Display d = act.getWindowManager().getDefaultDisplay(); android.view.Display.Mode cur = d.getMode();
            for (android.view.Display.Mode m : d.getSupportedModes())
                if (m.getPhysicalWidth() == cur.getPhysicalWidth() && m.getPhysicalHeight() == cur.getPhysicalHeight() && Math.round(m.getRefreshRate()) == p.fps) { lp.preferredDisplayModeId = m.getModeId(); break; }
            lp.preferredRefreshRate = p.fps;
        } catch (Throwable ignored) {}
        act.getWindow().setAttributes(lp);
        try { nativeRefresh(p.fps > 0 ? p.fps * 1000 : Math.round(act.getWindowManager().getDefaultDisplay().getRefreshRate() * 1000f)); } catch (Throwable ignored) {}
        if (p.keepOn) act.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON); else act.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        applySystemBars();
        if (p.kbMode == 2 && kbShown) toggleKeyboard();   // hardware-only: hide the on-screen keyboard
        lastBoxW = lastBoxH = lastSurfW = lastSurfH = -1; layoutStage();
    }

    private void applySystemBars() {
        View d = act.getWindow().getDecorView();
        if (Build.VERSION.SDK_INT >= 30) {
            act.getWindow().setDecorFitsSystemWindows(!p.fullscreen);
            android.view.WindowInsetsController c = act.getWindow().getInsetsController();
            if (c != null) { if (p.fullscreen) { c.hide(android.view.WindowInsets.Type.systemBars()); c.setSystemBarsBehavior(android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE); } else c.show(android.view.WindowInsets.Type.systemBars()); }
        }
        if (p.fullscreen) d.setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        else d.setSystemUiVisibility(View.SYSTEM_UI_FLAG_VISIBLE);
    }

    private void layoutStage() {
        int aw = stage.getWidth(), ah = stage.getHeight(); if (aw <= 0 || ah <= 0) return;
        int sw, sh, bw = aw, bh = ah;
        if (p.resMode == 1) { sw = Math.max(64, (aw * p.resPct / 100) & ~1); sh = Math.max(64, (ah * p.resPct / 100) & ~1); }
        else if (p.resMode == 2) {
            sw = Math.max(64, p.resW & ~1); sh = Math.max(64, p.resH & ~1);
            if (p.fit == 0) { float k = Math.min(aw / (float) sw, ah / (float) sh); bw = Math.round(sw * k); bh = Math.round(sh * k); }
        } else { sw = aw; sh = ah; }
        surfW = sw; surfH = sh;
        if (bw != lastBoxW || bh != lastBoxH) { lastBoxW = bw; lastBoxH = bh; FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) box.getLayoutParams(); lp.width = bw; lp.height = bh; lp.gravity = Gravity.CENTER; box.setLayoutParams(lp); }
        if (sw != lastSurfW || sh != lastSurfH) {
            lastSurfW = sw; lastSurfH = sh;
            if (p.resMode == 0) view.getHolder().setSizeFromLayout(); else view.getHolder().setFixedSize(sw, sh);
        }
        // interface scale: fixed, or from the effective density of the picture (a smaller picture stretched over the screen is bigger per pixel)
        int sc = p.uiScale > 0 ? p.uiScale : Math.max(1, Math.min(3, Math.round(act.getResources().getDisplayMetrics().densityDpi * (sw / (float) Math.max(1, bw)) / 240f)));
        curScale = sc;
        if (sc != lastSentScale) { lastSentScale = sc; if (nativeRunning()) nativeScale(sc); }
        applyZoom();
    }

    /** physical pixels of the picture for a point in the view's coordinates */
    private float kx() { return view.getWidth() > 0 ? surfW / (float) view.getWidth() : 1f; }
    private float ky() { return view.getHeight() > 0 ? surfH / (float) view.getHeight() : 1f; }
    private void motion(float vx, float vy) { lastVX = vx; lastVY = vy; nativeMotion(vx * kx(), vy * ky()); }
    private void btn(int b, int pressed) { nativeButton(b, pressed); if (pressed == 0) releaseLatched(); }

    @Override public void applyPointer() {
        boolean pad = p.touchMode == 1;
        cursor.setVisibility(pad ? View.VISIBLE : View.GONE); cursor.invalidate();
        updatePad(); lensHide(); magnifier = null;
        if (pad && cursor.x == 0 && cursor.y == 0) { cursor.x = Math.max(1, view.getWidth()) / 2f; cursor.y = Math.max(1, view.getHeight()) / 2f; motion(cursor.x, cursor.y); }
        if (modeItem != null) modeItem.setText(modeLabel());
        refreshQuick();
    }

    @Override public void applyChrome() {
        menuBtn.setVisibility(p.menuBtn && settingsView.getVisibility() != View.VISIBLE ? View.VISIBLE : View.GONE);
        keybar.setVisibility(p.keybar && (keyboardShown() || p.keybarPinned) ? View.VISIBLE : View.GONE);
        for (int i = 1; i < keyRows.size(); i++) keyRows.get(i).setVisibility(p.allRows ? View.VISIBLE : View.GONE);
        if (macroBarView != null) { macroBarView.setVisibility(p.macroBar ? View.VISIBLE : View.GONE); if (p.macroBar && macroPanel != null) try { macroPanel.reload(); } catch (Throwable ignored) {} }
        applyEdges(); placeBottom(); updatePad(); applyBarInset(); refreshQuick();
    }

    /** keep everything out of the rounded screen corners: fixed padding from settings, or from the corner radius reported by the system */
    private void applyEdges() {
        int pad = 0;
        if (p.edgePad >= 0) pad = ui.dp(p.edgePad);
        else if (Build.VERSION.SDK_INT >= 31 && lastIns != null) try {
            int mr = 0;
            for (int pos : new int[] {android.view.RoundedCorner.POSITION_TOP_LEFT, android.view.RoundedCorner.POSITION_TOP_RIGHT, android.view.RoundedCorner.POSITION_BOTTOM_LEFT, android.view.RoundedCorner.POSITION_BOTTOM_RIGHT}) {
                android.view.RoundedCorner rc = lastIns.getRoundedCorner(pos); if (rc != null) mr = Math.max(mr, rc.getRadius()); }
            pad = Math.round(mr * 0.32f);
        } catch (Throwable ignored) {}
        if (root.getPaddingLeft() != pad || root.getPaddingTop() != pad) root.setPadding(pad, pad, pad, pad);
    }

    /** the picture lives above the bars instead of under them, so nothing is hidden */
    private void applyBarInset() {
        int bar = bottomBar.getHeight() + ((FrameLayout.LayoutParams) bottomBar.getLayoutParams()).bottomMargin;
        int strip = menuBtn.getVisibility() == View.VISIBLE ? ui.dp(STRIP_DP + 2) : 0;
        FrameLayout.LayoutParams bl = (FrameLayout.LayoutParams) bottomBar.getLayoutParams();
        if (bl.rightMargin != strip) { bl.rightMargin = strip; bottomBar.setLayoutParams(bl); }
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) stage.getLayoutParams();
        int mb = p.barPush ? bar : 0, mr = p.barPush ? strip : 0;
        if (lp.bottomMargin != mb || lp.rightMargin != mr) { lp.bottomMargin = mb; lp.rightMargin = mr; stage.setLayoutParams(lp); }
    }

    private void placeBottom() {
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) bottomBar.getLayoutParams(); int m = Build.VERSION.SDK_INT >= 30 && p.fullscreen ? Math.max(0, imeBottom - root.getPaddingBottom()) : 0;
        if (lp.bottomMargin != m) { lp.bottomMargin = m; bottomBar.setLayoutParams(lp); }
    }

    private void updatePad() { padButtons.setVisibility((p.touchMode == 1 && p.padButtons) || zoom > 1.01f ? View.VISIBLE : View.GONE); }

    @Override public void close() { settingsView.setVisibility(View.GONE); applyChrome(); view.requestFocus(); }
    private void openSettings() { closeMenu(); settingsView.setVisibility(View.VISIBLE); menuBtn.setVisibility(View.GONE); }

    @Override public boolean onBack() { if (settingsView.getVisibility() == View.VISIBLE) { close(); return true; } if (menuWrap.getVisibility() == View.VISIBLE) { closeMenu(); return true; }
        long now = android.os.SystemClock.uptimeMillis(); if (now - lastBackT < 2000) return false;   // second "back" within 2 s leaves the window
        lastBackT = now; nativeKey(1, 1); nativeKey(1, 0); Toast.makeText(act, "Назад = Esc. Ещё раз — выйти из окна", Toast.LENGTH_SHORT).show(); return true; }
    private long lastBackT;
    @Override public void onFocus(boolean has) { if (has) { applySystemBars(); if (macroPanel != null && p.macroBar) try { macroPanel.reload(); } catch (Throwable ignored) {} } else releaseAllMods(); }
    @Override public void onNewIntent(Intent i) { if (i != null && i.getBooleanExtra("settings", false)) openSettings(); }

    // ------------------------------------------------------------------------------------------------ floating menu
    private String modeLabel() { return "🖱  Режим: " + (p.touchMode == 1 ? "тачпад" : "прямое касание"); }

    private void buildMenu() {
        LinearLayout col = new LinearLayout(act); col.setOrientation(LinearLayout.VERTICAL); col.setPadding(ui.dp(3), ui.dp(3), ui.dp(3), ui.dp(3));
        quick[0] = quickIcon(IconView.MENU, new Runnable() { public void run() { toggleMenu(); } }); col.addView(quick[0], quickLp());
        quick[1] = quickIcon(IconView.KEYBOARD, new Runnable() { public void run() { toggleKeyboard(); } }); col.addView(quick[1], quickLp());
        quick[2] = quickIcon(IconView.PANEL, new Runnable() { public void run() { p.keybarPinned = !(p.keybar && p.keybarPinned); if (p.keybarPinned) p.keybar = true; p.save(); applyChrome(); } }); col.addView(quick[2], quickLp());
        quick[3] = quickIcon(IconView.MACRO, new Runnable() { public void run() {
            if (macroPanel == null) { Toast.makeText(act, "Панель макросов не запустилась", Toast.LENGTH_SHORT).show(); return; }
            p.macroBar = !p.macroBar; p.save(); applyChrome(); } }); col.addView(quick[3], quickLp());
        quick[4] = quickIcon(IconView.LENS, new Runnable() { public void run() { p.lens = !p.lens; p.save(); lensHide(); refreshQuick(); } }); col.addView(quick[4], quickLp());
        quick[5] = quickIcon(IconView.ZOOM_IN, new Runnable() { public void run() {
            float cx = p.touchMode == 1 ? box.getLeft() + panX + cursor.x * zoom : stage.getWidth() / 2f, cy = p.touchMode == 1 ? box.getTop() + panY + cursor.y * zoom : stage.getHeight() / 2f;
            zoomAt(cx, cy, zoom * 1.5f); } }); col.addView(quick[5], quickLp());
        quick[6] = quickIcon(IconView.ZOOM_RESET, new Runnable() { public void run() { resetZoom(); } }); col.addView(quick[6], quickLp());
        quick[7] = quickIcon(IconView.MOUSE, new Runnable() { public void run() { p.touchMode = 1 - p.touchMode; p.save(); applyPointer(); } }); col.addView(quick[7], quickLp());
        ScrollView sv = new ScrollView(act); sv.setVerticalScrollBarEnabled(false); sv.setOverScrollMode(View.OVER_SCROLL_NEVER); sv.setBackground(ui.rect(0x80000000, 14, 0x33FFFFFF));
        sv.addView(col, new FrameLayout.LayoutParams(-1, -2)); menuBtn = sv;
        FrameLayout.LayoutParams slp = new FrameLayout.LayoutParams(ui.dp(STRIP_DP), -2, Gravity.END | Gravity.CENTER_VERTICAL); slp.rightMargin = ui.dp(2); root.addView(sv, slp);

        scrim = new View(act); scrim.setVisibility(View.GONE); scrim.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { closeMenu(); } });
        root.addView(scrim, new FrameLayout.LayoutParams(-1, -1));
        menuCard = new LinearLayout(act); menuCard.setOrientation(LinearLayout.VERTICAL); menuCard.setBackground(ui.rect(0xF2171A20, 16, 0x44FFFFFF)); menuCard.setPadding(ui.dp(6), ui.dp(6), ui.dp(6), ui.dp(6));
        menuWrap = new ScrollView(act); menuWrap.setVisibility(View.GONE); menuWrap.addView(menuCard, new FrameLayout.LayoutParams(-1, -2));
        menuCard.addView(menuItem("⚙  Настройки", new Runnable() { public void run() { openSettings(); } }));
        menuCard.addView(menuItem("⌨  Клавиатура", new Runnable() { public void run() { closeMenu(); toggleKeyboard(); } }));
        modeItem = menuItem(modeLabel(), new Runnable() { public void run() { p.touchMode = 1 - p.touchMode; p.save(); applyPointer(); closeMenu(); } });
        menuCard.addView(modeItem);
        keyItem = menuItem("", new Runnable() { public void run() { p.keybarPinned = !p.keybarPinned; if (p.keybarPinned) p.keybar = true; p.save(); applyChrome(); refreshMenu(); } }); menuCard.addView(keyItem);
        macroItem = menuItem("", new Runnable() { public void run() {
            if (macroPanel == null) { Toast.makeText(act, "Панель макросов не запустилась", Toast.LENGTH_SHORT).show(); return; }
            p.macroBar = !p.macroBar; p.save(); applyChrome(); refreshMenu(); } }); menuCard.addView(macroItem);
        menuCard.addView(menuItem("🔍  Увеличить", new Runnable() { public void run() { closeMenu(); float cx = lastTouchSX >= 0 ? lastTouchSX : stage.getWidth() / 2f, cy = lastTouchSY >= 0 ? lastTouchSY : stage.getHeight() / 2f; zoomAt(cx, cy, zoom * 1.5f); } }));
        menuCard.addView(menuItem("↺  Сбросить зум", new Runnable() { public void run() { closeMenu(); resetZoom(); } }));
        lensItem = menuItem("", new Runnable() { public void run() { p.lens = !p.lens; p.save(); lensHide(); refreshMenu(); } }); menuCard.addView(lensItem);
        menuCard.addView(menuItem("▤  Следующее окно", new Runnable() { public void run() { closeMenu(); nativeCycle(); } }));
        menuCard.addView(menuItem("✕  Закрыть Wayland", new Runnable() { public void run() { quit = true; act.finish(); } }));
        root.addView(menuWrap, new FrameLayout.LayoutParams(ui.dp(250), -2, Gravity.CENTER)); refreshMenu();
    }

    private TextView menuItem(String s, final Runnable r) {
        TextView t = ui.label(s, 16, 0xFFE9ECF1, false); t.setPadding(ui.dp(16), ui.dp(13), ui.dp(16), ui.dp(13));
        t.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { r.run(); } }); return t;
    }

    private void toggleMenu() { if (menuWrap.getVisibility() == View.VISIBLE) closeMenu(); else { refreshMenu(); scrim.setVisibility(View.VISIBLE); menuWrap.setVisibility(View.VISIBLE); } }
    private void closeMenu() { scrim.setVisibility(View.GONE); menuWrap.setVisibility(View.GONE); }
    private void refreshMenu() {
        modeItem.setText(modeLabel()); keyItem.setText("⌗  Панель клавиш: " + (p.keybar && p.keybarPinned ? "вкл" : "выкл")); macroItem.setText("★  Макросы: " + (p.macroBar ? "вкл" : "выкл"));
        lensItem.setText("🔎  Лупа: " + (p.lens ? "вкл" : "выкл"));
    }

    private LinearLayout.LayoutParams quickLp() { LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ui.dp(38), ui.dp(38)); lp.setMargins(0, ui.dp(2), 0, ui.dp(2)); return lp; }
    private IconView quickIcon(int type, final Runnable r) {
        IconView v = new IconView(act, type); v.setOnClickListener(new View.OnClickListener() { public void onClick(View x) { r.run(); } }); return v;
    }
    private void refreshQuick() {
        if (quick[0] == null) return;
        quick[1].setOn(kbShown); quick[2].setOn(p.keybar && p.keybarPinned); quick[3].setOn(p.macroBar); quick[4].setOn(p.lens); quick[6].setOn(zoom > 1.01f); quick[7].setOn(p.touchMode == 1);
    }

    /** round icon button drawn with paths (no resources) */
    private final class IconView extends View {
        static final int MENU = 0, KEYBOARD = 1, PANEL = 2, MACRO = 3, LENS = 4, ZOOM_IN = 5, ZOOM_RESET = 6, MOUSE = 7;
        private final int type; private boolean on; private final Paint pt = new Paint(Paint.ANTI_ALIAS_FLAG);
        IconView(Context c, int type) { super(c); this.type = type; setClickable(true); setOn(false); }
        void setOn(boolean b) { on = b; setBackground(ui.rect(on ? ui.accent : 0x55303640, 10, 0)); invalidate(); }
        @Override protected void onDraw(Canvas c) {
            float k = Math.min(getWidth(), getHeight()) / 36f, cx = getWidth() / 2f, cy = getHeight() / 2f;
            pt.setColor(on ? 0xFF0B1220 : 0xFFFFFFFF); pt.setStyle(Paint.Style.STROKE); pt.setStrokeWidth(2f * k); pt.setStrokeCap(Paint.Cap.ROUND); pt.setStrokeJoin(Paint.Join.ROUND);
            switch (type) {
                case MENU: for (int i = -1; i <= 1; i++) c.drawLine(cx - 9 * k, cy + i * 7 * k, cx + 9 * k, cy + i * 7 * k, pt); break;
                case KEYBOARD: {
                    c.drawRoundRect(cx - 12 * k, cy - 7 * k, cx + 12 * k, cy + 7 * k, 2 * k, 2 * k, pt); pt.setStyle(Paint.Style.FILL);
                    for (int i = 0; i < 5; i++) { c.drawCircle(cx - 8 * k + i * 4 * k, cy - 3 * k, 1.1f * k, pt); c.drawCircle(cx - 8 * k + i * 4 * k, cy + 0.5f * k, 1.1f * k, pt); }
                    pt.setStyle(Paint.Style.STROKE); pt.setStrokeWidth(1.8f * k); c.drawLine(cx - 6 * k, cy + 4 * k, cx + 6 * k, cy + 4 * k, pt); break; }
                case PANEL: c.drawRoundRect(cx - 12 * k, cy - 8 * k, cx + 12 * k, cy + 8 * k, 2 * k, 2 * k, pt); pt.setStyle(Paint.Style.FILL); c.drawRect(cx - 11 * k, cy + 1 * k, cx + 11 * k, cy + 7 * k, pt); break;
                case MACRO: {
                    Path st = new Path(); for (int i = 0; i < 10; i++) { double a = -Math.PI / 2 + i * Math.PI / 5; float r = (i % 2 == 0 ? 11f : 4.6f) * k;
                        float x = cx + (float) Math.cos(a) * r, y = cy + (float) Math.sin(a) * r; if (i == 0) st.moveTo(x, y); else st.lineTo(x, y); }
                    st.close(); c.drawPath(st, pt); break; }
                case LENS: case ZOOM_IN:
                    c.drawCircle(cx - 2 * k, cy - 2 * k, 7 * k, pt); pt.setStrokeWidth(3f * k); c.drawLine(cx + 3 * k, cy + 3 * k, cx + 10 * k, cy + 10 * k, pt);
                    if (type == ZOOM_IN) { pt.setStrokeWidth(1.8f * k); c.drawLine(cx - 5.5f * k, cy - 2 * k, cx + 1.5f * k, cy - 2 * k, pt); c.drawLine(cx - 2 * k, cy - 5.5f * k, cx - 2 * k, cy + 1.5f * k, pt); }
                    break;
                case ZOOM_RESET: {
                    float h = 9 * k, l = 5 * k;
                    for (int sx = -1; sx <= 1; sx += 2) for (int sy = -1; sy <= 1; sy += 2) { c.drawLine(cx + sx * h, cy + sy * h, cx + sx * (h - l), cy + sy * h, pt); c.drawLine(cx + sx * h, cy + sy * h, cx + sx * h, cy + sy * (h - l), pt); }
                    pt.setStyle(Paint.Style.FILL); c.drawCircle(cx, cy, 1.6f * k, pt); break; }
                case MOUSE:
                    c.drawRoundRect(cx - 7 * k, cy - 11 * k, cx + 7 * k, cy + 11 * k, 7 * k, 7 * k, pt); c.drawLine(cx, cy - 11 * k, cx, cy - 2 * k, pt); c.drawLine(cx - 7 * k, cy - 2 * k, cx + 7 * k, cy - 2 * k, pt); break;
            }
        }
    }

    // ------------------------------------------------------------------------------------------------ keyboard / key bar
    private TextView padKey(String label) {
        TextView t = ui.label(label, 13, 0xFFE9ECF1, true); t.setGravity(Gravity.CENTER); t.setSingleLine(true); t.setMinWidth(ui.dp(40)); t.setPadding(ui.dp(6), 0, ui.dp(6), 0);
        t.setBackground(ui.rect(0x33FFFFFF, 10, 0)); LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -1, 1); lp.setMargins(ui.dp(2), ui.dp(2), ui.dp(2), ui.dp(2)); t.setLayoutParams(lp); return t;
    }

    /** a real key: pressed while the finger is down (the client does the auto-repeat), released on lift; latched modifiers are released after it */
    private TextView pcKey(String label, final int evdev) {
        final TextView t = padKey(label);
        t.setOnTouchListener(new View.OnTouchListener() { @Override public boolean onTouch(View v, MotionEvent e) {
            int a = e.getActionMasked();
            if (a == MotionEvent.ACTION_DOWN) { nativeKey(evdev, 1); v.setAlpha(0.55f); }
            else if (a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) { nativeKey(evdev, 0); v.setAlpha(1f); releaseLatched(); }
            return true; } });
        return t;
    }

    private TextView symKey(final String ch) {
        TextView t = padKey(ch); t.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { typeChar(ch.charAt(0)); } }); return t;
    }

    private TextView modKey(String label, final int i) {
        TextView t = padKey(label); modBtn[i] = t; t.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { cycleMod(i); } }); return t;
    }

    private LinearLayout addRow() {
        HorizontalScrollView sv = new HorizontalScrollView(act); sv.setHorizontalScrollBarEnabled(false); sv.setFillViewport(true); sv.setOverScrollMode(View.OVER_SCROLL_NEVER);
        LinearLayout r = new LinearLayout(act); r.setOrientation(LinearLayout.HORIZONTAL); sv.addView(r, new FrameLayout.LayoutParams(-1, -1));
        keybar.addView(sv, new LinearLayout.LayoutParams(-1, ui.dp(36))); keyRows.add(sv); return r;
    }

    private void buildKeyRows() {
        LinearLayout r = addRow();
        r.addView(pcKey("Esc", 1)); r.addView(pcKey("Tab", 15)); r.addView(modKey("Ctrl", 0)); r.addView(modKey("Alt", 1)); r.addView(modKey("Shift", 2)); r.addView(modKey("Super", 3)); r.addView(pcKey("Enter", 28)); r.addView(pcKey("⌫", 14));
        r.addView(pcKey("←", 105)); r.addView(pcKey("↑", 103)); r.addView(pcKey("↓", 108)); r.addView(pcKey("→", 106));
        TextView kb = padKey("⌨"); kb.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { toggleKeyboard(); } }); r.addView(kb);
        TextView more = padKey("⋯"); more.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { p.allRows = !p.allRows; p.save(); applyChrome(); } }); r.addView(more);
        r = addRow();
        for (int i = 1; i <= 12; i++) r.addView(pcKey("F" + i, i <= 10 ? 58 + i : i == 11 ? 87 : 88));
        r = addRow();
        r.addView(pcKey("Home", 102)); r.addView(pcKey("End", 107)); r.addView(pcKey("PgUp", 104)); r.addView(pcKey("PgDn", 109)); r.addView(pcKey("Ins", 110)); r.addView(pcKey("Del", 111));
        r.addView(pcKey("PrtSc", 99)); r.addView(pcKey("Menu", 127));
        r = addRow();
        for (String c : "| ~ ` \\ { } [ ] < > / - _ = + ' \" ; : ! @ # $ % ^ & * ( )".split(" ")) r.addView(symKey(c));
    }

    private TextView holdBtn(String s, final int btnIdx) {
        final TextView t = ui.button(s, false, new Runnable() { public void run() {} }); LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, -1, 1); lp.setMargins(ui.dp(2), 0, ui.dp(2), 0); t.setLayoutParams(lp); t.setTextSize(13); t.setPadding(0, 0, 0, 0);
        t.setBackground(ui.rect(0x99000000, 12, 0x55FFFFFF));
        final boolean[] locked = new boolean[2];   // [0] held by a long press, [1] ignore the next lift
        final Runnable lockRun = new Runnable() { public void run() { locked[0] = true; t.setBackground(ui.rect(ui.accent, 12, 0x55FFFFFF)); t.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS); } };
        t.setOnTouchListener(new View.OnTouchListener() { @Override public boolean onTouch(View v, MotionEvent e) {
            int a = e.getActionMasked();
            if (a == MotionEvent.ACTION_DOWN) {
                if (locked[0]) { locked[0] = false; locked[1] = true; btn(btnIdx, 0); t.setBackground(ui.rect(0x99000000, 12, 0x55FFFFFF)); return true; }
                locked[1] = false; if (lastVX >= 0) motion(lastVX, lastVY); btn(btnIdx, 1); v.setAlpha(0.6f); if (btnIdx == 0) handler.postDelayed(lockRun, 450);
            } else if (a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) {
                handler.removeCallbacks(lockRun); v.setAlpha(1f);
                if (locked[1]) { locked[1] = false; return true; }
                if (!locked[0]) btn(btnIdx, 0);
            }
            return true; } });
        return t;
    }

    /** wheel buttons: scroll while held (dir -1 up, 1 down) */
    private TextView scrollBtn(String s, final int dir) {
        final TextView t = ui.button(s, false, new Runnable() { public void run() {} }); LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, -1, 1); lp.setMargins(ui.dp(2), 0, ui.dp(2), 0); t.setLayoutParams(lp); t.setTextSize(13); t.setPadding(0, 0, 0, 0);
        t.setBackground(ui.rect(0x99000000, 12, 0x55FFFFFF));
        final Runnable rep = new Runnable() { public void run() { if (lastVX >= 0) motion(lastVX, lastVY); nativeAxis(dir * 15f * p.scrollSpeed * (p.invScroll ? -1 : 1)); handler.postDelayed(this, 60); } };
        t.setOnTouchListener(new View.OnTouchListener() { @Override public boolean onTouch(View v, MotionEvent e) {
            int a = e.getActionMasked();
            if (a == MotionEvent.ACTION_DOWN) { v.setAlpha(0.6f); rep.run(); }
            else if (a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) { v.setAlpha(1f); handler.removeCallbacks(rep); }
            return true; } });
        return t;
    }

    private void paintMod(int i) {
        TextView b = modBtn[i]; if (b == null) return; int st = modState[i];
        b.setBackground(ui.rect(st == 2 ? ui.accent : st == 1 ? ((ui.accent & 0x00FFFFFF) | 0x77000000) : 0x33FFFFFF, 10, 0));
    }
    private void cycleMod(int i) {
        int old = modState[i], ns = (old + 1) % 3; modState[i] = ns;
        if (old == 0) nativeKey(MOD_EV[i], 1); else if (ns == 0) nativeKey(MOD_EV[i], 0);
        paintMod(i);
    }
    private void releaseLatched() { for (int i = 0; i < 4; i++) if (modState[i] == 1) { modState[i] = 0; nativeKey(MOD_EV[i], 0); paintMod(i); } }
    private void releaseAllMods() { for (int i = 0; i < 4; i++) if (modState[i] != 0) { modState[i] = 0; nativeKey(MOD_EV[i], 0); paintMod(i); } }
    private static boolean isModEv(int ev) { return ev == 29 || ev == 56 || ev == 42 || ev == 125 || ev == 97 || ev == 100 || ev == 54 || ev == 126; }

    private boolean kbShown;
    private boolean keyboardShown() { return kbShown; }
    private void toggleKeyboard() {
        InputMethodManager imm = (InputMethodManager) act.getSystemService(Context.INPUT_METHOD_SERVICE);
        if (p.kbMode == 2 && !kbShown) { Toast.makeText(act, "Режим ввода: только физическая клавиатура (Настройки → Клавиатура)", Toast.LENGTH_SHORT).show(); return; }
        kbShown = !kbShown; view.requestFocus(); applyChrome();
        if (kbShown) imm.showSoftInput(view, InputMethodManager.SHOW_FORCED); else imm.hideSoftInputFromWindow(view.getWindowToken(), 0);
    }

    // A hardware key can reach us twice: as a key event and as text committed by the IME. The same character from the other path within 80 ms is dropped.
    private int lastC = -1; private long lastT; private boolean lastPhys;
    private long lastEvT = -1; private int lastEvK = -1, lastEvA = -1;
    private void typeChar(int c, boolean phys) {
        long now = android.os.SystemClock.uptimeMillis();
        if (c == lastC && phys != lastPhys && now - lastT < 80) { lastC = -1; return; }
        lastC = c; lastT = now; lastPhys = phys;
        typeChar(c);
    }

    private void typeChar(int c) {
        if (c > 127) { if (!warnedNonAscii) { warnedNonAscii = true; Toast.makeText(act, "Пока поддерживается ввод только латиницей и цифрами", Toast.LENGTH_LONG).show(); } return; }
        nativeChar(c); if (modState[2] != 0) nativeKey(42, 1);   // the compositor releases Shift after a shifted character: hold it again
        releaseLatched();
    }

    // Android keycode -> Linux evdev code (hardware keyboards and special keys)
    private static int evdev(int k) {
        switch (k) {
            case KeyEvent.KEYCODE_ENTER: case KeyEvent.KEYCODE_NUMPAD_ENTER: return 28; case KeyEvent.KEYCODE_DEL: return 14; case KeyEvent.KEYCODE_FORWARD_DEL: return 111;
            case KeyEvent.KEYCODE_TAB: return 15; case KeyEvent.KEYCODE_ESCAPE: return 1; case KeyEvent.KEYCODE_SPACE: return 57;
            case KeyEvent.KEYCODE_DPAD_UP: return 103; case KeyEvent.KEYCODE_DPAD_DOWN: return 108; case KeyEvent.KEYCODE_DPAD_LEFT: return 105; case KeyEvent.KEYCODE_DPAD_RIGHT: return 106;
            case KeyEvent.KEYCODE_MOVE_HOME: return 102; case KeyEvent.KEYCODE_MOVE_END: return 107; case KeyEvent.KEYCODE_PAGE_UP: return 104; case KeyEvent.KEYCODE_PAGE_DOWN: return 109;
            case KeyEvent.KEYCODE_INSERT: return 110; case KeyEvent.KEYCODE_CTRL_LEFT: case KeyEvent.KEYCODE_CTRL_RIGHT: return 29; case KeyEvent.KEYCODE_ALT_LEFT: case KeyEvent.KEYCODE_ALT_RIGHT: return 56;
            case KeyEvent.KEYCODE_SHIFT_LEFT: case KeyEvent.KEYCODE_SHIFT_RIGHT: return 42;
            case KeyEvent.KEYCODE_F1: return 59; case KeyEvent.KEYCODE_F2: return 60; case KeyEvent.KEYCODE_F3: return 61; case KeyEvent.KEYCODE_F4: return 62; case KeyEvent.KEYCODE_F5: return 63;
            case KeyEvent.KEYCODE_F6: return 64; case KeyEvent.KEYCODE_F7: return 65; case KeyEvent.KEYCODE_F8: return 66; case KeyEvent.KEYCODE_F9: return 67; case KeyEvent.KEYCODE_F10: return 68;
            case KeyEvent.KEYCODE_F11: return 87; case KeyEvent.KEYCODE_F12: return 88;
            case KeyEvent.KEYCODE_SYSRQ: return 99; case KeyEvent.KEYCODE_META_LEFT: return 125; case KeyEvent.KEYCODE_META_RIGHT: return 126;
            case KeyEvent.KEYCODE_BREAK: return 119; case KeyEvent.KEYCODE_SCROLL_LOCK: return 70; case KeyEvent.KEYCODE_CAPS_LOCK: return 58; default: return 0;
        }
    }

    private static final int[] LETTER_EV = {30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44};
    /** like evdev(), plus letters, digits and Menu: used by macros, which may press any key */
    static int evdevAny(int k) {
        int e = evdev(k); if (e != 0) return e;
        if (k >= KeyEvent.KEYCODE_A && k <= KeyEvent.KEYCODE_Z) return LETTER_EV[k - KeyEvent.KEYCODE_A];
        if (k >= KeyEvent.KEYCODE_1 && k <= KeyEvent.KEYCODE_9) return 2 + (k - KeyEvent.KEYCODE_1);
        if (k == KeyEvent.KEYCODE_0) return 11;
        if (k == KeyEvent.KEYCODE_MENU) return 127;
        return 0;
    }

    /** Input mode (settings): 0 both, 1 on-screen keyboard only, 2 hardware keyboard only. The on-screen keyboard reports the virtual device id (-1). */
    private boolean keyAllowed(KeyEvent e) {
        boolean phys = e.getDeviceId() != android.view.KeyCharacterMap.VIRTUAL_KEYBOARD;
        return p.kbMode == 0 || (p.kbMode == 2 ? phys : !phys);
    }

    private boolean handleKey(KeyEvent e) {
        boolean down = e.getAction() == KeyEvent.ACTION_DOWN; if (e.getAction() == KeyEvent.ACTION_MULTIPLE) return false;
        if (e.getEventTime() == lastEvT && e.getKeyCode() == lastEvK && e.getAction() == lastEvA) return true;   // the very same event delivered twice (view + IME)
        lastEvT = e.getEventTime(); lastEvK = e.getKeyCode(); lastEvA = e.getAction();
        int code = evdev(e.getKeyCode());
        if ((code != 0 || e.getUnicodeChar(e.getMetaState() & ~(KeyEvent.META_CTRL_MASK | KeyEvent.META_ALT_MASK)) > 0) && !keyAllowed(e)) return true;   // input mode: hardware only / on-screen only
        if (code != 0) { if (down || e.getAction() == KeyEvent.ACTION_UP) nativeKey(code, down ? 1 : 0); if (!down && !isModEv(code)) releaseLatched(); return true; }
        int u = e.getUnicodeChar(e.getMetaState() & ~(KeyEvent.META_CTRL_MASK | KeyEvent.META_ALT_MASK));
        if (u > 0 && down) {
            if (e.isCtrlPressed()) { nativeKey(29, 1); nativeChar(Character.toLowerCase(u)); nativeKey(29, 0); } else typeChar(u, e.getDeviceId() != android.view.KeyCharacterMap.VIRTUAL_KEYBOARD);
            return true;
        }
        return u > 0;
    }

    // ------------------------------------------------------------------------------------------------ pointer cursor (touchpad mode)
    private final class CursorView extends View {
        float x, y; private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG), line = new Paint(Paint.ANTI_ALIAS_FLAG); private final Path arrow = new Path();
        CursorView(Context c) { super(c); fill.setColor(Color.WHITE); line.setColor(Color.BLACK); line.setStyle(Paint.Style.STROKE); line.setStrokeWidth(3f); setClickable(false); }
        @Override protected void onDraw(Canvas c) {
            float u = ui.dp(1) * p.curSize; arrow.reset(); arrow.moveTo(x, y); arrow.lineTo(x, y + 20 * u); arrow.lineTo(x + 5 * u, y + 15.5f * u); arrow.lineTo(x + 9 * u, y + 24 * u);
            arrow.lineTo(x + 12 * u, y + 22.5f * u); arrow.lineTo(x + 8 * u, y + 14.5f * u); arrow.lineTo(x + 14 * u, y + 14.5f * u); arrow.close();
            c.drawPath(arrow, fill); c.drawPath(arrow, line);
        }
    }

    // ------------------------------------------------------------------------------------------------ the picture
    private final class WlView extends SurfaceView implements SurfaceHolder.Callback {
        private boolean leftDown, twoFinger, moved, pinchUsed, dzSwallow; private float downX, downY, lastY, accY, twoDist, dzX, dzY, pd0, pz0, pcx, pcy; private long twoStart, dzT; private int pinchMode; private final int slop;
        private final Runnable longPress = new Runnable() { @Override public void run() {
            if (!moved && leftDown) { btn(0, 0); btn(1, 1); btn(1, 0); leftDown = false; } } };

        WlView(Context c) { super(c); getHolder().addCallback(this); setFocusable(true); setFocusableInTouchMode(true); slop = ViewConfiguration.get(c).getScaledTouchSlop();
            if (Build.VERSION.SDK_INT >= 24) setPointerIcon(PointerIcon.getSystemIcon(c, PointerIcon.TYPE_NULL)); }   // hide Android's own mouse cursor over the picture: the compositor draws its own

        @Override public void surfaceCreated(SurfaceHolder h) {}
        @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int hh) {
            nativeSurface(h.getSurface(), new File(act.getFilesDir(), "usr/tmp").getAbsolutePath(), w, hh, curScale); lastSentScale = curScale;
            try { nativeRefresh(p.fps > 0 ? p.fps * 1000 : Math.round(act.getWindowManager().getDefaultDisplay().getRefreshRate() * 1000f)); } catch (Throwable ignored) {}
        }
        @Override public void surfaceDestroyed(SurfaceHolder h) { nativeSurface(null, "", 0, 0, 0); }

        // ---- touchpad mode
        private long padT, lastTapT; private float padLX, padLY, padDX, padDY, padScroll; private int padMax; private boolean padMoved, padDrag, padIgnore, padTwoMoved, padLong;
        private final Runnable padLongRun = new Runnable() { @Override public void run() {
            if (padMax != 1 || padMoved || padDrag || p.longMode == 2) return;
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS); padLong = true; motion(cursor.x, cursor.y);
            if (p.longMode == 0) { padDrag = true; btn(0, 1); } else { btn(1, 1); btn(1, 0); } } };

        private boolean padTouch(MotionEvent e) {
            float x = e.getX(), y = e.getY(); long now = e.getEventTime(); float w = getWidth(), h = getHeight();
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    padT = now; padLX = padDX = x; padLY = padDY = y; padMax = 1; padMoved = padTwoMoved = padIgnore = padLong = false; padDrag = false; handler.removeCallbacks(padLongRun); handler.postDelayed(padLongRun, 450);
                    if (p.tapDrag && now - lastTapT < 280) { padDrag = true; motion(cursor.x, cursor.y); btn(0, 1); }
                    return true;
                case MotionEvent.ACTION_POINTER_DOWN:
                    handler.removeCallbacks(padLongRun); if (padDrag) { btn(0, 0); padDrag = false; }
                    padMax = 2; padLY = (e.getY(0) + e.getY(1)) / 2; padScroll = 0; padTwoMoved = false; return true;
                case MotionEvent.ACTION_POINTER_UP: padIgnore = true; return true;
                case MotionEvent.ACTION_MOVE:
                    if (padMax >= 2) {
                        if (e.getPointerCount() >= 2) { float my = (e.getY(0) + e.getY(1)) / 2; padScroll += padLY - my; if (Math.abs(padLY - my) > 1) padTwoMoved = true; padLY = my;
                            if (Math.abs(padScroll) >= 6) { nativeAxis(padScroll / 5f * p.scrollSpeed * (p.invScroll ? -1 : 1)); padScroll = 0; } }
                    } else if (!padIgnore) {
                        float dx = x - padLX, dy = y - padLY; padLX = x; padLY = y;
                        if (!padMoved && Math.hypot(x - padDX, y - padDY) > slop) { padMoved = true; handler.removeCallbacks(padLongRun); }
                        float sp = (float) Math.hypot(dx, dy); float gain = p.sens * (p.accel ? (sp > 25 ? 2.4f : sp > 8 ? 1.8f : 1.2f) : 1.5f);
                        cursor.x = Math.max(0, Math.min(w - 1, cursor.x + dx * gain)); cursor.y = Math.max(0, Math.min(h - 1, cursor.y + dy * gain));
                        motion(cursor.x, cursor.y); cursor.invalidate(); followCursor(); lensShow(cursor.x, cursor.y); handler.removeCallbacks(lensHideRun); handler.postDelayed(lensHideRun, 1200);
                    }
                    return true;
                case MotionEvent.ACTION_UP:
                    handler.removeCallbacks(padLongRun);
                    if (padDrag) { btn(0, 0); padDrag = false; lastTapT = 0; }
                    else if (padLong) { }
                    else if (p.tapClick && padMax == 1 && !padMoved && now - padT < 250) { motion(cursor.x, cursor.y); btn(0, 1); btn(0, 0); lastTapT = now; }
                    else if (p.tapClick && padMax == 2 && !padTwoMoved && now - padT < 350) { motion(cursor.x, cursor.y); btn(1, 1); btn(1, 0); }
                    return true;
                case MotionEvent.ACTION_CANCEL:
                    handler.removeCallbacks(padLongRun); if (padDrag) { btn(0, 0); padDrag = false; } return true;
                default: return true;
            }
        }

        // ---- physical mouse (tool type MOUSE): absolute position, buttons, wheel; drawn with the compositor's own cursor
        private int mouseBtns;
        private boolean isMouse(MotionEvent e) { return e.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE || (e.getSource() & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE; }
        private void mouseCursor(float x, float y) { cursor.x = x; cursor.y = y; if (cursor.getVisibility() != View.VISIBLE) cursor.setVisibility(View.VISIBLE); cursor.invalidate(); }
        private boolean mouseTouch(MotionEvent e) {
            float x = e.getX(), y = e.getY(); mouseCursor(x, y); motion(x, y);
            int a = e.getActionMasked(), bs = (a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) ? 0 : e.getButtonState(), ch = bs ^ mouseBtns;
            if ((ch & MotionEvent.BUTTON_PRIMARY) != 0) btn(0, (bs & MotionEvent.BUTTON_PRIMARY) != 0 ? 1 : 0);
            if ((ch & MotionEvent.BUTTON_SECONDARY) != 0) btn(1, (bs & MotionEvent.BUTTON_SECONDARY) != 0 ? 1 : 0);
            if ((ch & MotionEvent.BUTTON_TERTIARY) != 0) btn(2, (bs & MotionEvent.BUTTON_TERTIARY) != 0 ? 1 : 0);
            mouseBtns = bs; return true;
        }
        @Override public boolean onGenericMotionEvent(MotionEvent e) {
            if (isMouse(e)) {
                if (p.mouseMode == 1) return true;
                switch (e.getActionMasked()) {
                    case MotionEvent.ACTION_HOVER_MOVE: case MotionEvent.ACTION_HOVER_ENTER: mouseCursor(e.getX(), e.getY()); motion(e.getX(), e.getY()); return true;
                    case MotionEvent.ACTION_SCROLL: mouseCursor(e.getX(), e.getY()); motion(e.getX(), e.getY());
                        nativeAxis(-e.getAxisValue(MotionEvent.AXIS_VSCROLL) * 15f * p.scrollSpeed * (p.invScroll ? -1 : 1)); return true;
                    default: return true;
                }
            }
            return super.onGenericMotionEvent(e);
        }

        @Override public boolean onTouchEvent(MotionEvent e) {
            if (isMouse(e)) { if (p.mouseMode == 1) return true; return mouseTouch(e); }
            if (p.mouseMode == 2) return true;   // mouse-only mode: touches on the picture are ignored
            try { if (zoomGesture(e)) return true; } catch (Throwable ignored) {}
            if (p.touchMode == 0 && cursor.getVisibility() == View.VISIBLE) cursor.setVisibility(View.GONE);
            if (e.getActionMasked() == MotionEvent.ACTION_POINTER_DOWN && e.getPointerCount() >= 3) {   // three fingers: menu
                handler.removeCallbacks(longPress); if (leftDown) { btn(0, 0); leftDown = false; } toggleMenu(); return true; }
            if (p.touchMode == 1) return padTouch(e);
            float x = e.getX(), y = e.getY();
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    moved = false; twoFinger = false; downX = x; downY = y; motion(x, y); btn(0, 1); leftDown = true; lensShow(x, y);
                    handler.postDelayed(longPress, 550); return true;
                case MotionEvent.ACTION_POINTER_DOWN:
                    handler.removeCallbacks(longPress); if (leftDown) { btn(0, 0); leftDown = false; }
                    if (!twoFinger) { twoStart = e.getEventTime(); twoDist = 0; }
                    twoFinger = true; lastY = (e.getY(0) + e.getY(1)) / 2; accY = 0; lensHide(); return true;
                case MotionEvent.ACTION_MOVE:
                    if (twoFinger && e.getPointerCount() >= 2) {
                        float my = (e.getY(0) + e.getY(1)) / 2; accY += (lastY - my); twoDist += Math.abs(lastY - my); lastY = my;
                        if (Math.abs(accY) >= 6) { nativeAxis(accY / 5f * p.scrollSpeed * (p.invScroll ? -1 : 1)); accY = 0; }
                    } else if (!twoFinger) {
                        if (!moved && Math.hypot(x - downX, y - downY) > slop) { moved = true; handler.removeCallbacks(longPress); }
                        motion(x, y); lensShow(x, y);
                    }
                    return true;
                case MotionEvent.ACTION_UP: case MotionEvent.ACTION_CANCEL:
                    handler.removeCallbacks(longPress); if (leftDown) { btn(0, 0); leftDown = false; }
                    if (twoFinger && !pinchUsed && twoDist < slop && e.getActionMasked() == MotionEvent.ACTION_UP && e.getEventTime() - twoStart < 350) { if (lastVX >= 0) motion(lastVX, lastVY); btn(1, 1); btn(1, 0); }
                    twoFinger = false; lensHide(); return true;
                default: return true;
            }
        }

        private float[] stageLoc() { int[] l = new int[2]; stage.getLocationOnScreen(l); return new float[] {l[0], l[1]}; }

        /** double tap zoom and pinch zoom / pan; returns true when the event is consumed */
        private boolean zoomGesture(MotionEvent e) {
            int a = e.getActionMasked();
            if (a == MotionEvent.ACTION_DOWN) {
                pinchUsed = false; dzSwallow = false; pinchMode = 0; float[] o = stageLoc(); lastTouchSX = e.getRawX() - o[0]; lastTouchSY = e.getRawY() - o[1];
                if (p.dblZoom && e.getEventTime() - dzT < 300 && Math.hypot(e.getRawX() - dzX, e.getRawY() - dzY) < 2 * slop) {
                    dzT = 0; dzSwallow = true; handler.removeCallbacks(longPress); handler.removeCallbacks(padLongRun);
                    if (zoom > 1.01f) resetZoom(); else zoomAt(lastTouchSX, lastTouchSY, 2.5f); return true; }
                dzT = e.getEventTime(); dzX = e.getRawX(); dzY = e.getRawY(); return false;
            }
            if (dzSwallow) { if (a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) dzSwallow = false; return true; }
            if (!p.pinch || Build.VERSION.SDK_INT < 29) return false;
            if (a == MotionEvent.ACTION_POINTER_DOWN && e.getPointerCount() == 2) {
                pd0 = (float) Math.hypot(e.getRawX(0) - e.getRawX(1), e.getRawY(0) - e.getRawY(1)); pz0 = zoom;
                pcx = (e.getRawX(0) + e.getRawX(1)) / 2; pcy = (e.getRawY(0) + e.getRawY(1)) / 2; pinchMode = zoom > 1.01f ? 2 : 1; pinchUsed = pinchMode == 2; return false;
            }
            if (a == MotionEvent.ACTION_MOVE && e.getPointerCount() >= 2 && pinchMode != 0) {
                float d = (float) Math.hypot(e.getRawX(0) - e.getRawX(1), e.getRawY(0) - e.getRawY(1)), cx = (e.getRawX(0) + e.getRawX(1)) / 2, cy = (e.getRawY(0) + e.getRawY(1)) / 2;
                if (pinchMode == 1) {
                    float dd = Math.abs(d - pd0), dc = (float) Math.hypot(cx - pcx, cy - pcy);
                    if (dd > 2 * slop && dd > dc) { pinchMode = 2; pinchUsed = true; } else if (dc > slop) pinchMode = 3; else return true;
                }
                if (pinchMode == 3) return false;
                float[] o = stageLoc(); zoomAt(cx - o[0], cy - o[1], pz0 * d / Math.max(1f, pd0)); panX += cx - pcx; panY += cy - pcy; pcx = cx; pcy = cy; applyZoom();
                padTwoMoved = true; return true;
            }
            if (a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) { pinchMode = 0; if (zoom > 1.001f && zoom < 1.08f) resetZoom(); }
            return false;
        }

        @Override public boolean onCheckIsTextEditor() { return true; }
        @Override public InputConnection onCreateInputConnection(EditorInfo o) {
            o.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            o.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_ACTION_NONE;
            return new BaseInputConnection(this, false) {
                @Override public boolean commitText(CharSequence t, int pos) { if (WlScreen.this.p.kbMode == 2) return true; for (int i = 0; i < t.length(); i++) typeChar(t.charAt(i), false); return true; }
                @Override public boolean setComposingText(CharSequence t, int p) { return true; }
                @Override public boolean finishComposingText() { return true; }
                @Override public boolean deleteSurroundingText(int before, int after) { if (WlScreen.this.p.kbMode == 2) return true; for (int i = 0; i < before; i++) { nativeKey(14, 1); nativeKey(14, 0); } return true; }
                @Override public boolean sendKeyEvent(KeyEvent e) { return handleKey(e); } };
        }
        @Override public boolean onKeyDown(int k, KeyEvent e) { return handleKey(e) || super.onKeyDown(k, e); }
        @Override public boolean onKeyUp(int k, KeyEvent e) { return handleKey(e) || super.onKeyUp(k, e); }
    }

    // ------------------------------------------------------------------------------------------------ zoom, pan, magnifier
    private void applyZoom() {
        int bw = lastBoxW > 0 ? lastBoxW : box.getWidth(), bh = lastBoxH > 0 ? lastBoxH : box.getHeight();
        if (zoom < 1.001f) { zoom = 1f; panX = panY = 0; }
        panX = Math.max(-(zoom - 1) * bw, Math.min(0, panX)); panY = Math.max(-(zoom - 1) * bh, Math.min(0, panY));
        box.setPivotX(0); box.setPivotY(0); box.setScaleX(zoom); box.setScaleY(zoom); box.setTranslationX(panX); box.setTranslationY(panY);
        zoomChip.setText(String.format(Locale.US, "×%.1f  ✕", zoom)); zoomChip.setVisibility(zoom > 1.01f ? View.VISIBLE : View.GONE);
        updatePad();
    }

    /** zoom so that the picture point under (stageX, stageY) stays under that screen point */
    private void zoomAt(float stageX, float stageY, float nz) {
        float bx = (stageX - box.getLeft() - panX) / zoom; float by = (stageY - box.getTop() - panY) / zoom;
        zoom = Math.max(1f, Math.min(6f, nz));
        panX = stageX - box.getLeft() - bx * zoom; panY = stageY - box.getTop() - by * zoom; applyZoom();
    }

    private void resetZoom() { zoom = 1f; panX = panY = 0; applyZoom(); }

    /** touchpad mode while zoomed in: keep the cursor away from the screen edge by panning */
    private void followCursor() {
        if (zoom <= 1.01f || !p.zoomFollow) return;
        float sx = box.getLeft() + panX + cursor.x * zoom, sy = box.getTop() + panY + cursor.y * zoom, m = ui.dp(48), w = stage.getWidth(), h = stage.getHeight();
        if (sx < m) panX += m - sx; else if (sx > w - m) panX -= sx - (w - m);
        if (sy < m) panY += m - sy; else if (sy > h - m) panY -= sy - (h - m);
        applyZoom();
    }

    private final Runnable lensHideRun = new Runnable() { public void run() { lensHide(); } };
    private void lensShow(float x, float y) {
        if (!p.lens || Build.VERSION.SDK_INT < 29) return;
        try {
            if (magnifier == null) magnifier = new android.widget.Magnifier.Builder(view).setInitialZoom(p.lensZoom).setSize(ui.dp(110), ui.dp(110)).setCornerRadius(ui.dp(55))
                .setDefaultSourceToMagnifierOffset(0, -ui.dp(75)).build();
            ((android.widget.Magnifier) magnifier).show(x, y);
        } catch (Throwable ignored) {}
    }
    private void lensHide() { try { if (magnifier != null && Build.VERSION.SDK_INT >= 29) ((android.widget.Magnifier) magnifier).dismiss(); } catch (Throwable ignored) {} }

    // ------------------------------------------------------------------------------------------------ macros -> compositor
    private final class WlSink implements MacroRunner.Sink {
        private final boolean[] mine = new boolean[4];
        @Override public Context context() { return act; }
        @Override public boolean has(String k) { Integer c = MacroRunner.codeOf(k); return c != null && evdevAny(c) != 0; }
        @Override public synchronized void key(String name, int code, boolean down, int meta) {
            int ev = evdevAny(code); if (ev == 0) return;
            int[] masks = {KeyEvent.META_CTRL_ON, KeyEvent.META_ALT_ON, KeyEvent.META_SHIFT_ON, KeyEvent.META_META_ON};
            if (down) {
                for (int i = 0; i < 4; i++) if ((meta & masks[i]) != 0 && modState[i] == 0 && !mine[i]) { mine[i] = true; nativeKey(MOD_EV[i], 1); }
                nativeKey(ev, 1);
            } else {
                nativeKey(ev, 0);
                for (int i = 0; i < 4; i++) if (mine[i]) { mine[i] = false; nativeKey(MOD_EV[i], 0); }
            }
        }
        @Override public void text(String t) {
            if (t == null) return; boolean skipped = false;
            for (int i = 0; i < t.length(); i++) {
                char c = t.charAt(i);
                if (c == '\r' || c == '\n') { nativeKey(28, 1); nativeKey(28, 0); } else if (c == '\t') { nativeKey(15, 1); nativeKey(15, 0); }
                else if (c >= 32 && c < 127) nativeChar(c); else skipped = true;
            }
            if (skipped && !warnedNonAscii) { warnedNonAscii = true; act.runOnUiThread(new Runnable() { public void run() { Toast.makeText(act, "Пока поддерживается ввод только латиницей и цифрами", Toast.LENGTH_LONG).show(); } }); }
        }
    }

    // the compositor (and the programs connected to it) outlive the window; only the close button stops it
    @Override public void onDestroy() { handler.removeCallbacksAndMessages(null); lensHide(); releaseAllMods(); if (quit) nativeStop(); }
}
