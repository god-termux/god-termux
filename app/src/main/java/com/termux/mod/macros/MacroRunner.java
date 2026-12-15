package com.termux.mod.macros;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.SystemClock;
import android.view.KeyEvent;
import com.termux.app.TermuxActivity;
import com.termux.terminal.TerminalSession;
import com.termux.view.TerminalView;
import java.util.*;

/** Plays a macro into a sink (terminal or Wayland): key down/up with modifier state, combos, hold, pauses in ms, text, clipboard, chained macros. */
public final class MacroRunner {
    private MacroRunner() {}

    /** Where macro events go. Called from the macro thread; implementations hop to the UI thread themselves if needed. */
    public interface Sink {
        Context context();
        boolean has(String key);
        void key(String name, int androidCode, boolean down, int meta);
        void text(String s);
    }

    public static final LinkedHashMap<String, Integer> KEYS = new LinkedHashMap<>();
    /** Keys that only a Wayland sink can deliver; the terminal sink skips them. */
    public static final LinkedHashMap<String, Integer> EXTRA_KEYS = new LinkedHashMap<>();
    public static final List<String> MODIFIERS = Arrays.asList("CTRL", "ALT", "SHIFT");
    static {
        KEYS.put("CTRL", KeyEvent.KEYCODE_CTRL_LEFT); KEYS.put("ALT", KeyEvent.KEYCODE_ALT_LEFT); KEYS.put("SHIFT", KeyEvent.KEYCODE_SHIFT_LEFT);
        KEYS.put("ESC", KeyEvent.KEYCODE_ESCAPE); KEYS.put("TAB", KeyEvent.KEYCODE_TAB); KEYS.put("ENTER", KeyEvent.KEYCODE_ENTER);
        KEYS.put("BACKSPACE", KeyEvent.KEYCODE_DEL); KEYS.put("DELETE", KeyEvent.KEYCODE_FORWARD_DEL); KEYS.put("SPACE", KeyEvent.KEYCODE_SPACE);
        KEYS.put("INSERT", KeyEvent.KEYCODE_INSERT);
        KEYS.put("UP", KeyEvent.KEYCODE_DPAD_UP); KEYS.put("DOWN", KeyEvent.KEYCODE_DPAD_DOWN); KEYS.put("LEFT", KeyEvent.KEYCODE_DPAD_LEFT); KEYS.put("RIGHT", KeyEvent.KEYCODE_DPAD_RIGHT);
        KEYS.put("HOME", KeyEvent.KEYCODE_MOVE_HOME); KEYS.put("END", KeyEvent.KEYCODE_MOVE_END); KEYS.put("PGUP", KeyEvent.KEYCODE_PAGE_UP); KEYS.put("PGDN", KeyEvent.KEYCODE_PAGE_DOWN);
        for (int i = 1; i <= 12; i++) KEYS.put("F" + i, KeyEvent.KEYCODE_F1 + i - 1);
        for (char c = 'A'; c <= 'Z'; c++) KEYS.put(String.valueOf(c), KeyEvent.KEYCODE_A + (c - 'A'));
        for (char c = '0'; c <= '9'; c++) KEYS.put(String.valueOf(c), KeyEvent.KEYCODE_0 + (c - '0'));
        EXTRA_KEYS.put("SUPER", KeyEvent.KEYCODE_META_LEFT); EXTRA_KEYS.put("PRTSC", KeyEvent.KEYCODE_SYSRQ); EXTRA_KEYS.put("MENU", KeyEvent.KEYCODE_MENU);
    }

    public static Integer codeOf(String k) {
        Integer c = KEYS.get(k); return c != null ? c : EXTRA_KEYS.get(k);
    }

    private static int flag(String k) {
        if ("CTRL".equals(k)) return KeyEvent.META_CTRL_ON | KeyEvent.META_CTRL_LEFT_ON;
        if ("ALT".equals(k)) return KeyEvent.META_ALT_ON | KeyEvent.META_ALT_LEFT_ON;
        if ("SHIFT".equals(k)) return KeyEvent.META_SHIFT_ON | KeyEvent.META_SHIFT_LEFT_ON;
        if ("SUPER".equals(k)) return KeyEvent.META_META_ON | KeyEvent.META_META_LEFT_ON;
        return 0;
    }

    private static int modsFlags(String mods) {
        int f = 0; if (mods != null) for (String p : mods.split("\\+")) f |= flag(p.trim()); return f;
    }

    /** Terminal sink: exactly the previous behaviour (key events into TerminalView, text into the current session). */
    public static final class TermuxSink implements Sink {
        private final TermuxActivity act;
        public TermuxSink(TermuxActivity a) { act = a; }
        @Override public Context context() { return act; }
        @Override public boolean has(String key) { return KEYS.containsKey(key); }
        @Override public void key(String name, final int code, final boolean down, final int meta) {
            act.runOnUiThread(new Runnable() { @Override public void run() {
                TerminalView v = act.getTerminalView(); if (v == null) return;
                long t = SystemClock.uptimeMillis();
                KeyEvent e = new KeyEvent(t, t, down ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, code, 0, meta);
                if (down) v.onKeyDown(code, e); else v.onKeyUp(code, e);
            } });
        }
        @Override public void text(final String txt) {
            act.runOnUiThread(new Runnable() { @Override public void run() { TerminalSession s = act.getCurrentSession(); if (s != null && txt != null && !txt.isEmpty()) s.write(txt); } });
        }
    }

    public static void run(TermuxActivity act, Macro m, MacroStore store) { run(new TermuxSink(act), m, store); }

    public static void run(final Sink sink, final Macro m, final MacroStore store) {
        new Thread(new Runnable() { @Override public void run() {
            try { play(sink, m, store, 0); } catch (InterruptedException ignored) {} catch (Throwable ignored) {}
        } }, "god-macro").start();
    }

    public static void runLoop(TermuxActivity act, Macro m, MacroStore store, java.util.concurrent.atomic.AtomicBoolean on, long gapMs) {
        runLoop(new TermuxSink(act), m, store, on, gapMs);
    }

    /** Repeats the macro until the flag is cleared (hold / loop mode). gapMs = pause between repeats. */
    public static void runLoop(final Sink sink, final Macro m, final MacroStore store, final java.util.concurrent.atomic.AtomicBoolean on, final long gapMs) {
        new Thread(new Runnable() { @Override public void run() {
            try { while (on.get()) { play(sink, m, store, 0); if (!on.get()) break; Thread.sleep(gapMs); } } catch (InterruptedException ignored) {} catch (Throwable ignored) {}
        } }, "god-macro-loop").start();
    }

    private static void play(Sink sink, Macro m, MacroStore store, int depth) throws InterruptedException {
        if (depth > 8) return;                                        // chains: protect against macros that call each other forever
        int meta = 0; final Set<String> held = new HashSet<>();
        try {
            for (int r = 0; r < Math.max(1, m.repeat); r++) {
                for (Macro.Step s : m.steps) {
                    if (Macro.Step.DELAY.equals(s.t)) { Thread.sleep(Math.max(0, Math.min(s.ms, 60000))); continue; }
                    if (Macro.Step.TEXT.equals(s.t)) { sink.text(s.s); continue; }
                    if (Macro.Step.CLIP.equals(s.t)) {
                        Context ctx = sink.context();
                        ClipboardManager cm = (ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE);
                        ClipData cd = cm == null ? null : cm.getPrimaryClip();
                        if (cd != null && cd.getItemCount() > 0) sink.text(String.valueOf(cd.getItemAt(0).coerceToText(ctx)));
                        continue;
                    }
                    if (Macro.Step.MACRO.equals(s.t)) { Macro other = store == null ? null : store.find(s.s); if (other != null) play(sink, other, store, depth + 1); continue; }
                    Integer code = codeOf(s.k); if (code == null || !sink.has(s.k)) continue;
                    if (Macro.Step.COMBO.equals(s.t)) { int mm = meta | modsFlags(s.mods); sink.key(s.k, code, true, mm); sink.key(s.k, code, false, mm); continue; }
                    if (Macro.Step.HOLD.equals(s.t)) { sink.key(s.k, code, true, meta); Thread.sleep(Math.max(0, Math.min(s.ms, 60000))); sink.key(s.k, code, false, meta); continue; }
                    int f = flag(s.k);
                    if (f != 0) {                                     // modifier key step: only tracked state, no real key event
                        if (Macro.Step.DOWN.equals(s.a)) meta |= f; else if (Macro.Step.UP.equals(s.a)) meta &= ~f;
                        continue;
                    }
                    if (!Macro.Step.UP.equals(s.a)) { sink.key(s.k, code, true, meta); held.add(s.k); }
                    if (!Macro.Step.DOWN.equals(s.a)) { sink.key(s.k, code, false, meta); held.remove(s.k); }
                }
            }
        } finally {
            for (String k : held) { Integer c = codeOf(k); if (c != null) sink.key(k, c, false, 0); }   // never leave a key stuck
        }
    }
}
