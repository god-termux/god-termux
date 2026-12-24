package dev.gpui.mobile;

import android.Manifest;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.Process;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.Toast;

import java.util.HashSet;
import java.util.Set;

/** Thin Android shell hosting the GPUI NativeActivity surface, IME bridge, insets, clipboard, intents and TerminalService. */
public final class TerminalActivity extends GpuiInputActivity {
    private static native void nativeOnInsets(int topPx, int bottomPx, int imeBottomPx);
    private static native void nativeCommitText(String text, int kind);
    private static final int DIRECT = 0, DRAFT = 1, SEND_DRAFT = 2;
    private DraftEditText draftEditor;
    private boolean editingDraft;
    private int editorToken = DRAFT;
    private boolean syncingDraft;
    private static native boolean nativeHardwareKey(int keyCode, int unicodeChar, boolean ctrl, boolean alt, boolean shift);
    static native void nativeServiceAction(int kind);
    /** Kinds of nativeServiceAction, besides 0 (exit) and 1 (paused). */
    static final int SHARED = 2, RELOAD = 3, STORAGE = 4;
    private static final int STORAGE_REQUEST = 7;
    private static final StringBuilder sShared = new StringBuilder();

    private static volatile TerminalActivity sInstance;
    private final Set<Integer> consumedHardwareKeys = new HashSet<>();

    static void commit(String s) {
        if (s == null || s.isEmpty()) return;
        try {
            TerminalActivity act = sInstance;
            if (act != null && !act.editingDraft) nativeCommitText(s, DIRECT);
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    // The terminal proxy discards committed text. Use an ordinary Android editor
    // here so the IME can query and replace the whole composing word and its context.
    private DraftEditText createDraftEditor() {
        DraftEditText editor = new DraftEditText(this);
        editor.setAlpha(0f);
        editor.setPadding(0, 0, 0, 0);
        editor.addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            public void onTextChanged(CharSequence s, int start, int before, int count) {}
            public void afterTextChanged(Editable text) {
                if (editingDraft && !syncingDraft) nativeCommitText(text.toString(), editorToken);
            }
        });
        editor.setOnEditorActionListener((v, action, event) -> {
            boolean send = event == null ? action == EditorInfo.IME_ACTION_SEND
                    : event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0;
            if (editorToken != DRAFT) return false;
            if (editingDraft && send) {
                nativeCommitText(editor.getText().toString(), SEND_DRAFT);
                replaceDraft("");
            }
            return true;
        });
        addContentView(editor, new ViewGroup.LayoutParams(1, 1));
        return editor;
    }

    private void replaceDraft(String text) {
        syncingDraft = true;
        try {
            draftEditor.setText(text);
            draftEditor.setSelection(draftEditor.length());
            if (draftEditor.hasFocus()) getSystemService(InputMethodManager.class).restartInput(draftEditor);
        } finally {
            syncingDraft = false;
        }
    }

    // Called only for route changes and toolbar edits. Echoing each keystroke back
    // into EditText would cancel composition and clear the keyboard suggestions.
    public static void setDraft(String text, int token, boolean multiline) {
        TerminalActivity act = sInstance;
        if (act == null) return;
        act.runOnUiThread(() -> {
            if (act != sInstance) return;
            act.editingDraft = text != null;
            act.editorToken = token;
            if (text == null) {
                if (act.draftEditor != null) {
                    act.draftEditor.clearFocus();
                    act.draftEditor.setVisibility(View.GONE);
                }
                return;
            }
            if (act.draftEditor == null) act.draftEditor = act.createDraftEditor();
            act.syncingDraft = true; // Reconfiguring the editor can replace its Editable.
            act.draftEditor.setMultilineMode(multiline);
            act.draftEditor.setVisibility(View.VISIBLE);
            act.replaceDraft(text);
            act.draftEditor.requestFocus();
        });
    }

    @Override public void gpuiShowKeyboard(int keyboardType, long session) {
        runOnUiThread(() -> {
            if (!editingDraft) {
                super.gpuiShowKeyboard(keyboardType, session);
                return;
            }
            draftEditor.requestFocus();
            getSystemService(InputMethodManager.class).showSoftInput(
                    draftEditor, InputMethodManager.SHOW_IMPLICIT);
        });
    }

    static void onServiceAction(int kind) {
        try {
            nativeServiceAction(kind);
        } catch (UnsatisfiedLinkError ignored) {
        }
        if (kind == 0) exit();
    }

    /** The user has left for good. A window opened meanwhile cancels it. */
    private static volatile boolean sExiting;

    /** Closes the window and then the process, so that the next start is a clean one. */
    private static void exit() {
        sExiting = true;
        new Handler(Looper.getMainLooper()).post(() -> {
            TerminalActivity act = sInstance;
            if (act == null) {
                endProcess();
            } else if (sExiting && !act.isFinishing() && !act.isDestroyed()) {
                act.finishAndRemoveTask();
            }
        });
    }

    private static void endProcess() {
        if (sExiting) Process.killProcess(Process.myPid());
    }

    /** Back with nothing left to close: the window and the sessions stay. */
    @SuppressWarnings("unused")
    public static void leave() {
        TerminalActivity act = sInstance;
        if (act != null) act.runOnUiThread(() -> act.moveTaskToBack(true));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        sInstance = this;
        sExiting = false;
        super.onCreate(savedInstanceState);
        TerminalService.start(this);

        View decor = getWindow().getDecorView();
        decor.setOnApplyWindowInsetsListener((v, insets) -> {
            dispatchInsets(insets);
            return v.onApplyWindowInsets(insets);
        });
        decor.requestApplyInsets();
    }

    @Override
    protected void onResume() {
        super.onResume();
        sInstance = this;
        getWindow().getDecorView().requestApplyInsets();
    }

    /** Keeps text for the prompt until Rust takes it: the native library may not be loaded yet. */
    static void share(String text) {
        synchronized (sShared) {
            sShared.append(text);
        }
        onServiceAction(SHARED);
    }

    @SuppressWarnings("unused")
    public static String takeShared() {
        synchronized (sShared) {
            String text = sShared.toString();
            sShared.setLength(0);
            return text;
        }
    }

    @SuppressWarnings("unused")
    public static void toast(String text) {
        TerminalActivity act = sInstance;
        if (act != null) act.runOnUiThread(() -> Toast.makeText(act, text, Toast.LENGTH_LONG).show());
    }

    @SuppressWarnings("unused")
    public static void requestStorage() {
        TerminalActivity act = sInstance;
        if (act == null) return;
        act.runOnUiThread(() -> {
            if (act.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED) {
                onServiceAction(STORAGE);
            } else {
                act.requestPermissions(new String[]{Manifest.permission.READ_EXTERNAL_STORAGE,
                        Manifest.permission.WRITE_EXTERNAL_STORAGE}, STORAGE_REQUEST);
            }
        });
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] names, int[] results) {
        super.onRequestPermissionsResult(code, names, results);
        if (code != STORAGE_REQUEST || results.length == 0) return;
        if (checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED) {
            onServiceAction(STORAGE);
        } else if (!shouldShowRequestPermissionRationale(Manifest.permission.WRITE_EXTERNAL_STORAGE)) {
            // Android no longer shows the question after two refusals.
            Toast.makeText(this, "Включите доступ к файлам в разрешениях приложения", Toast.LENGTH_LONG).show();
            startActivity(new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", getPackageName(), null)));
        }
    }

    @Override
    protected void onPause() {
        onServiceAction(1); // Stop playback even when Android cancels a gesture off-screen.
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        if (sInstance == this) {
            sInstance = null;
        }
        super.onDestroy();
        if (sInstance == null) endProcess();
    }

    @SuppressWarnings("deprecation")
    private static void dispatchInsets(WindowInsets insets) {
        if (insets == null) return;
        int topPx;
        int bottomPx;
        int imeBottomPx;
        if (Build.VERSION.SDK_INT >= 30) {
            // Вырез камеры нужен отдельно: в полном экране строки состояния нет.
            Insets sys = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            Insets ime = insets.getInsets(WindowInsets.Type.ime());
            topPx = sys.top;
            bottomPx = sys.bottom;
            imeBottomPx = ime.bottom;
        } else {
            topPx = insets.getSystemWindowInsetTop();
            int totalBottom = insets.getSystemWindowInsetBottom();
            int stableBottom = insets.getStableInsetBottom();
            bottomPx = stableBottom;
            imeBottomPx = Math.max(0, totalBottom - stableBottom);
        }
        try {
            nativeOnInsets(topPx, bottomPx, imeBottomPx);
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    static boolean isModifierKey(int code) {
        switch (code) {
            case KeyEvent.KEYCODE_CTRL_LEFT:
            case KeyEvent.KEYCODE_CTRL_RIGHT:
            case KeyEvent.KEYCODE_ALT_LEFT:
            case KeyEvent.KEYCODE_ALT_RIGHT:
            case KeyEvent.KEYCODE_SHIFT_LEFT:
            case KeyEvent.KEYCODE_SHIFT_RIGHT:
            case KeyEvent.KEYCODE_META_LEFT:
            case KeyEvent.KEYCODE_META_RIGHT:
            case KeyEvent.KEYCODE_FUNCTION:
            case KeyEvent.KEYCODE_CAPS_LOCK:
            case KeyEvent.KEYCODE_NUM_LOCK:
            case KeyEvent.KEYCODE_SCROLL_LOCK:
                return true;
            default:
                return false;
        }
    }

    static boolean isButton(int code) {
        return code == KeyEvent.KEYCODE_DPAD_CENTER || code == KeyEvent.KEYCODE_BUTTON_A
                || code == KeyEvent.KEYCODE_BUTTON_B;
    }

    static boolean isSpecialHardwareKey(int code) {
        if (code >= KeyEvent.KEYCODE_F1 && code <= KeyEvent.KEYCODE_F12) {
            return true;
        }
        switch (code) {
            case KeyEvent.KEYCODE_DPAD_UP:
            case KeyEvent.KEYCODE_DPAD_DOWN:
            case KeyEvent.KEYCODE_DPAD_LEFT:
            case KeyEvent.KEYCODE_DPAD_RIGHT:
            case KeyEvent.KEYCODE_DPAD_CENTER:
            case KeyEvent.KEYCODE_BUTTON_A:
            case KeyEvent.KEYCODE_BUTTON_B:
            case KeyEvent.KEYCODE_TAB:
            case KeyEvent.KEYCODE_ESCAPE:
            case KeyEvent.KEYCODE_PAGE_UP:
            case KeyEvent.KEYCODE_PAGE_DOWN:
            case KeyEvent.KEYCODE_MOVE_HOME:
            case KeyEvent.KEYCODE_MOVE_END:
            case KeyEvent.KEYCODE_FORWARD_DEL:
            case KeyEvent.KEYCODE_INSERT:
                return true;
            default:
                return false;
        }
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent e) {
        int code = e.getKeyCode();
        if (code == KeyEvent.KEYCODE_BACK) {
            // Rust closes whatever is on top or calls leave(). Android's own answer
            // would destroy the window.
            if (e.getAction() == KeyEvent.ACTION_DOWN) {
                consumedHardwareKeys.add(code);
            } else if (consumedHardwareKeys.remove(code) && !e.isCanceled()) {
                boolean handled = false;
                try {
                    handled = nativeHardwareKey(code, 0, false, false, false);
                } catch (UnsatisfiedLinkError ignored) {
                }
                if (!handled) leave();
            }
            return true;
        }
        if (editingDraft && draftEditor != null && draftEditor.hasFocus()
                && !(e.isCtrlPressed() && e.isAltPressed())) {
            if (draftEditor.handleDelete(e)) return true;
            return super.dispatchKeyEvent(e);
        }
        if (code == KeyEvent.KEYCODE_VOLUME_UP
                || code == KeyEvent.KEYCODE_VOLUME_DOWN
                || code == KeyEvent.KEYCODE_VOLUME_MUTE
                || isModifierKey(code)) {
            return super.dispatchKeyEvent(e);
        }

        boolean ctrl = e.isCtrlPressed();
        boolean alt = e.isAltPressed();
        boolean shift = e.isShiftPressed();
        boolean intercept = isSpecialHardwareKey(code) || ctrl || alt;

        if (intercept) {
            if (e.getAction() == KeyEvent.ACTION_DOWN && e.getRepeatCount() > 0 && isButton(code)) {
                // Holding a button presses it once.
                if (consumedHardwareKeys.contains(code)) return true;
            } else if (e.getAction() == KeyEvent.ACTION_DOWN) {
                int unicode = e.getUnicodeChar(shift ? KeyEvent.META_SHIFT_ON : 0);
                boolean handled = false;
                try {
                    handled = nativeHardwareKey(code, unicode, ctrl, alt, shift);
                } catch (UnsatisfiedLinkError ignored) {
                }
                if (handled) {
                    consumedHardwareKeys.add(code);
                    return true;
                }
            } else if (e.getAction() == KeyEvent.ACTION_UP) {
                if (consumedHardwareKeys.remove(code)) {
                    return true;
                }
            }
        }
        return super.dispatchKeyEvent(e);
    }

    @SuppressWarnings({"unused", "deprecation"})
    public static void setFullscreen(boolean on) {
        TerminalActivity act = sInstance;
        if (act == null) return;
        act.runOnUiThread(() -> {
            View decor = act.getWindow().getDecorView();
            if (Build.VERSION.SDK_INT >= 30) {
                WindowInsetsController bars = decor.getWindowInsetsController();
                if (bars == null) return;
                if (on) {
                    bars.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                    bars.hide(WindowInsets.Type.systemBars());
                } else {
                    bars.show(WindowInsets.Type.systemBars());
                }
            } else {
                int flags = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION;
                int now = decor.getSystemUiVisibility();
                decor.setSystemUiVisibility(on ? now | flags : now & ~flags);
            }
            decor.requestApplyInsets();
        });
    }

    @SuppressWarnings("unused")
    public static void setKeepScreenOn(boolean on) {
        TerminalActivity act = sInstance;
        if (act == null) return;
        act.runOnUiThread(() -> {
            if (on) {
                act.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                act.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
    }

    @SuppressWarnings("unused")
    public static void performHaptic(int kind) {
        TerminalActivity act = sInstance;
        if (act == null) return;
        int feedback = kind == 1
                ? HapticFeedbackConstants.LONG_PRESS
                : HapticFeedbackConstants.KEYBOARD_TAP;
        act.runOnUiThread(() -> {
            View decor = act.getWindow().getDecorView();
            if (decor != null) {
                decor.performHapticFeedback(feedback);
            }
        });
    }

    @SuppressWarnings("unused")
    public static void updateSessionNotification(int sessionCount, boolean wakeLockHeld) {
        TerminalService.update(sessionCount, wakeLockHeld);
    }

    @SuppressWarnings("unused")
    public static boolean toggleWakeLock() {
        return TerminalService.toggleWakeLock();
    }

    @SuppressWarnings("unused")
    public static boolean isWakeLockHeld() {
        return TerminalService.isWakeLockHeld();
    }

    @SuppressWarnings("unused")
    public static void requestShutdown() {
        TerminalService.stop(sInstance);
        exit();
    }
}
