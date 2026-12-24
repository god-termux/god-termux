package dev.gpui.mobile;

import android.view.KeyEvent;

/** Uses Android key constants only. No Android runtime is needed on this path. */
public final class HardwareKeyTest {
    private static void check(int key, boolean modifier, boolean special) {
        if (TerminalActivity.isModifierKey(key) != modifier
                || TerminalActivity.isSpecialHardwareKey(key) != special) {
            throw new AssertionError("Unexpected keyboard routing for key " + key);
        }
    }

    public static void main(String[] args) {
        check(KeyEvent.KEYCODE_CTRL_LEFT, true, false);
        check(KeyEvent.KEYCODE_SHIFT_RIGHT, true, false);
        check(KeyEvent.KEYCODE_ALT_RIGHT, true, false);
        check(KeyEvent.KEYCODE_F1, false, true);
        check(KeyEvent.KEYCODE_F12, false, true);
        check(KeyEvent.KEYCODE_DPAD_LEFT, false, true);
        check(KeyEvent.KEYCODE_DPAD_CENTER, false, true);
        check(KeyEvent.KEYCODE_BUTTON_A, false, true);
        check(KeyEvent.KEYCODE_FORWARD_DEL, false, true);
        check(KeyEvent.KEYCODE_ESCAPE, false, true);
        check(KeyEvent.KEYCODE_A, false, false);
        check(KeyEvent.KEYCODE_DEL, false, false);
        check(KeyEvent.KEYCODE_BACK, false, false);
        System.out.println("PASS: hardware keys, modifiers and regular input");
    }
}
