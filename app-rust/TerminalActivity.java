package dev.gpui.mobile;

import android.app.ActivityManager;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.text.Editable;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.Toast;

import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/** Thin Android shell hosting the GPUI NativeActivity surface, IME bridge, insets, clipboard, intents and TerminalService. */
public final class TerminalActivity extends GpuiInputActivity {
    private static native void nativeOnInsets(int topPx, int bottomPx, int imeBottomPx);
    private static native void nativeCommitText(String text, int kind);
    private static final int DIRECT = 0, DRAFT = 1, SEND_DRAFT = 2;
    private DraftEditText draftEditor;
    private boolean editingDraft;
    private boolean syncingDraft;
    private static native boolean nativeHardwareKey(int keyCode, int unicodeChar, boolean ctrl, boolean alt, boolean shift);
    static native void nativeServiceAction(int kind);

    private static volatile TerminalActivity sInstance;
    private final Set<Integer> consumedHardwareKeys = new HashSet<>();
    private ClipboardManager clipboard;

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
        editor.setSingleLine(true);
        editor.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT);
        editor.setImeOptions(EditorInfo.IME_ACTION_SEND | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        editor.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        // A clipboard suggestion may contain several lines, even in a single-line
        // editor. Only the explicit Send action should create a shell return.
        editor.setFilters(new InputFilter[] { (source, start, end, dest, dstart, dend) -> {
            for (int i = start; i < end; i++) {
                if (source.charAt(i) == '\n' || source.charAt(i) == '\r') {
                    return source.subSequence(start, end).toString()
                            .replace("\r\n", " ").replace('\r', ' ').replace('\n', ' ');
                }
            }
            return null;
        } });
        editor.addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            public void onTextChanged(CharSequence s, int start, int before, int count) {}
            public void afterTextChanged(Editable text) {
                if (editingDraft && !syncingDraft) nativeCommitText(text.toString(), DRAFT);
            }
        });
        editor.setOnEditorActionListener((v, action, event) -> {
            boolean send = event == null ? action == EditorInfo.IME_ACTION_SEND
                    : event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0;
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
    public static void setDraft(String text) {
        TerminalActivity act = sInstance;
        if (act == null) return;
        act.runOnUiThread(() -> {
            if (act != sInstance) return;
            act.editingDraft = text != null;
            if (text == null) {
                if (act.draftEditor != null) {
                    act.draftEditor.clearFocus();
                    act.draftEditor.setVisibility(View.GONE);
                }
                return;
            }
            if (act.draftEditor == null) act.draftEditor = act.createDraftEditor();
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
        TerminalActivity act = sInstance;
        if (kind == 0 && act != null) {
            act.runOnUiThread(() -> {
                if (!act.isFinishing() && !act.isDestroyed()) {
                    act.finishAndRemoveTask();
                }
            });
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        sInstance = this;
        super.onCreate(savedInstanceState);
        clipboard = getSystemService(ClipboardManager.class);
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

    @Override
    protected void onDestroy() {
        if (sInstance == this) {
            sInstance = null;
        }
        super.onDestroy();
    }

    @SuppressWarnings("deprecation")
    private static void dispatchInsets(WindowInsets insets) {
        if (insets == null) return;
        int topPx;
        int bottomPx;
        int imeBottomPx;
        if (Build.VERSION.SDK_INT >= 30) {
            Insets sys = insets.getInsets(WindowInsets.Type.systemBars());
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

    private static boolean isModifierKey(int code) {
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

    private static boolean isSpecialHardwareKey(int code) {
        if (code >= KeyEvent.KEYCODE_F1 && code <= KeyEvent.KEYCODE_F12) {
            return true;
        }
        switch (code) {
            case KeyEvent.KEYCODE_DPAD_UP:
            case KeyEvent.KEYCODE_DPAD_DOWN:
            case KeyEvent.KEYCODE_DPAD_LEFT:
            case KeyEvent.KEYCODE_DPAD_RIGHT:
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
        if (editingDraft && draftEditor != null && draftEditor.hasFocus()
                && !(e.isCtrlPressed() && e.isAltPressed())) {
            if (draftEditor.handleDelete(e)) return true;
            return super.dispatchKeyEvent(e);
        }
        if (code == KeyEvent.KEYCODE_VOLUME_UP
                || code == KeyEvent.KEYCODE_VOLUME_DOWN
                || code == KeyEvent.KEYCODE_VOLUME_MUTE
                || code == KeyEvent.KEYCODE_BACK
                || isModifierKey(code)) {
            return super.dispatchKeyEvent(e);
        }

        boolean ctrl = e.isCtrlPressed();
        boolean alt = e.isAltPressed();
        boolean shift = e.isShiftPressed();
        boolean intercept = isSpecialHardwareKey(code) || ctrl || alt;

        if (intercept) {
            if (e.getAction() == KeyEvent.ACTION_DOWN) {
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

    @SuppressWarnings("unused")
    public static void setClipboardText(String text) {
        TerminalActivity act = sInstance;
        if (act == null || text == null) return;
        act.runOnUiThread(() -> {
            ClipboardManager cm = act.clipboard != null ? act.clipboard : act.getSystemService(ClipboardManager.class);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText("Terminal", text));
            }
        });
    }

    @SuppressWarnings("unused")
    public static String getClipboardText() {
        TerminalActivity act = sInstance;
        if (act == null) return "";
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return readClipboardOnMain(act);
        }
        AtomicReference<String> out = new AtomicReference<>("");
        CountDownLatch latch = new CountDownLatch(1);
        act.runOnUiThread(() -> {
            try {
                out.set(readClipboardOnMain(act));
            } finally {
                latch.countDown();
            }
        });
        try {
            latch.await(500, TimeUnit.MILLISECONDS);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        String res = out.get();
        return res != null ? res : "";
    }

    private static String readClipboardOnMain(TerminalActivity act) {
        try {
            ClipboardManager cm = act.clipboard != null ? act.clipboard : act.getSystemService(ClipboardManager.class);
            if (cm == null) return "";
            ClipData clip = cm.getPrimaryClip();
            if (clip == null || clip.getItemCount() == 0) return "";
            CharSequence seq = clip.getItemAt(0).coerceToText(act);
            return seq != null ? seq.toString() : "";
        } catch (RuntimeException ignored) {
            return "";
        }
    }

    @SuppressWarnings("unused")
    public static void openDevSettings() {
        TerminalActivity act = sInstance;
        if (act == null) return;
        act.runOnUiThread(() -> {
            try {
                act.startActivity(new Intent(android.provider.Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS));
            } catch (RuntimeException ex) {
                Toast.makeText(act, "Не удалось открыть настройки", Toast.LENGTH_SHORT).show();
            }
        });
    }

    @SuppressWarnings("unused")
    public static void openUrl(String url) {
        TerminalActivity act = sInstance;
        if (act == null || url == null || url.isEmpty()) return;
        act.runOnUiThread(() -> {
            try {
                Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
                act.startActivity(intent);
            } catch (ActivityNotFoundException | IllegalArgumentException ex) {
                Toast.makeText(act, "Нет браузера", Toast.LENGTH_SHORT).show();
            }
        });
    }

    @SuppressWarnings("unused")
    public static void shareText(String title, String text) {
        TerminalActivity act = sInstance;
        if (act == null || text == null || text.isEmpty()) return;
        String safeTitle = (title != null && !title.isEmpty()) ? title : "Share";
        act.runOnUiThread(() -> {
            try {
                Intent send = new Intent(Intent.ACTION_SEND)
                        .setType("text/plain")
                        .putExtra(Intent.EXTRA_TEXT, text);
                act.startActivity(Intent.createChooser(send, safeTitle));
            } catch (RuntimeException ignored) {
            }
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
        if (kind == 2) {
            try {
                Vibrator vib = act.getSystemService(Vibrator.class);
                if (vib != null && vib.hasVibrator()) {
                    vib.vibrate(VibrationEffect.createOneShot(40L, VibrationEffect.DEFAULT_AMPLITUDE));
                }
            } catch (RuntimeException ignored) {
            }
            return;
        }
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

    @SuppressWarnings({"unused", "deprecation"})
    public static String getTermuxEnvBlock() {
        TerminalActivity act = sInstance;
        if (act == null) return "";
        StringBuilder sb = new StringBuilder();
        PackageManager pm = act.getPackageManager();
        if (pm == null) return "";

        try {
            PackageInfo pi = pm.getPackageInfo("com.termux", 0);
            ApplicationInfo ai = pi.applicationInfo;
            if (pi.versionName != null) {
                appendEnv(sb, "TERMUX_VERSION", pi.versionName);
                appendEnv(sb, "TERMUX_APP__VERSION_NAME", pi.versionName);
            }
            long code = Build.VERSION.SDK_INT >= 28 ? pi.getLongVersionCode() : pi.versionCode;
            appendEnv(sb, "TERMUX_APP__VERSION_CODE", String.valueOf(code));
            appendEnv(sb, "TERMUX_APP__PACKAGE_NAME", "com.termux");

            String pid = findProcessPid(act, "com.termux");
            if (pid != null) {
                appendEnv(sb, "TERMUX_APP__PID", pid);
            }

            if (ai != null) {
                appendEnv(sb, "TERMUX_APP__UID", String.valueOf(ai.uid));
                appendEnv(sb, "TERMUX_APP__TARGET_SDK", String.valueOf(ai.targetSdkVersion));
                appendEnv(sb, "TERMUX_APP__IS_DEBUGGABLE_BUILD",
                        String.valueOf((ai.flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0));
                if (ai.sourceDir != null) {
                    appendEnv(sb, "TERMUX_APP__APK_PATH", ai.sourceDir);
                }
                appendEnv(sb, "TERMUX_APP__IS_INSTALLED_ON_EXTERNAL_STORAGE",
                        String.valueOf((ai.flags & ApplicationInfo.FLAG_EXTERNAL_STORAGE) != 0));
            }

            String filesDir = "/data/data/com.termux/files";
            try {
                Context termuxCtx = act.createPackageContext("com.termux", 0);
                if (termuxCtx != null && termuxCtx.getFilesDir() != null) {
                    filesDir = termuxCtx.getFilesDir().getAbsolutePath();
                }
            } catch (PackageManager.NameNotFoundException | SecurityException ignored) {
            }
            appendEnv(sb, "TERMUX_APP__FILES_DIR", filesDir);
            appendEnv(sb, "TERMUX_APP__PACKAGE_MANAGER", "apt");
            appendEnv(sb, "TERMUX_APP__PACKAGE_VARIANT", "apt-android-7");
        } catch (PackageManager.NameNotFoundException ignored) {
        }

        try {
            PackageInfo apiPi = pm.getPackageInfo("com.termux.api", 0);
            if (apiPi.applicationInfo != null && apiPi.applicationInfo.enabled && apiPi.versionName != null) {
                appendEnv(sb, "TERMUX_API_APP__VERSION_NAME", apiPi.versionName);
            }
        } catch (PackageManager.NameNotFoundException ignored) {
        }

        return sb.toString();
    }

    private static void appendEnv(StringBuilder sb, String key, String value) {
        if (value == null || value.contains("\n") || value.contains("\r")) return;
        sb.append(key).append('=').append(value).append('\n');
    }

    private static String findProcessPid(Context ctx, String processName) {
        try {
            ActivityManager am = (ActivityManager) ctx.getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) return null;
            List<ActivityManager.RunningAppProcessInfo> procs = am.getRunningAppProcesses();
            if (procs == null) return null;
            for (ActivityManager.RunningAppProcessInfo p : procs) {
                if (processName.equals(p.processName)) {
                    return String.valueOf(p.pid);
                }
            }
        } catch (RuntimeException ignored) {
        }
        return null;
    }

    @SuppressWarnings("unused")
    public static void requestShutdown() {
        TerminalActivity act = sInstance;
        TerminalService.stop(act);
        if (act != null) {
            act.runOnUiThread(() -> {
                if (!act.isFinishing() && !act.isDestroyed()) {
                    act.finishAndRemoveTask();
                }
            });
        }
    }
}
