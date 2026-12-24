package dev.gpui.mobile;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;

/** Types into the real Editor through the real Rust code. No window or keyboard is needed. */
public final class EditorTest {
    static { System.loadLibrary("terminal_demo"); }

    /** Android classes and methods that src/java.rs names but this Android does not have. */
    private static native String missing();
    /** Everything the app has received since the last call, a line per event. */
    static native String events();
    static native void useDraft(Object editor, int token, boolean multiline);
    static native void useTerminal(Object editor);

    static void same(String what, String actual, String expected) {
        if (!actual.equals(expected)) throw new AssertionError(what + "\nExpected:\n" + expected + "\nGot:\n" + actual);
    }

    static void key(InputConnection ime, int code) {
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, code));
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, code));
    }

    private static final int DEL = KeyEvent.KEYCODE_DEL;

    public static void run(Context context) throws Exception {
        mainThread();
        same("Missing in this Android", missing(), "");
        terminal(context);
        draft(context);
        code(context);
    }

    private static void mainThread() throws Exception {
        Rust.on("test task", null, null, 0);
        Rust.on("test task", null, null, 0);
        same("Tasks ran too early", events(), "");
        new Handler(Looper.getMainLooper()).post(() -> { throw new Done(); });
        try { Looper.loop(); } catch (Done expected) { }
        same("Tasks from Rust", events(), "task\ntask\n");
    }
    private static final class Done extends RuntimeException { }

    private static void terminal(Context context) {
        Editor editor = new Editor(context);
        useTerminal(editor);
        editor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_B));
        same("A hardware key before the keyboard connects", events(), "direct \"b\"\n");
        EditorInfo info = new EditorInfo();
        InputConnection ime = editor.onCreateInputConnection(info);
        if ((info.inputType & InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS) == 0) throw new AssertionError("Suggestions in a terminal");

        ime.commitText("ls", 1);
        same("Typed text", events(), "direct \"ls\"\n");
        ime.setComposingText("при", 1);
        ime.setComposingText("прив", 1);
        same("An unfinished word waits", events(), "");
        ime.commitText("привет ", 1);
        same("A finished word", events(), "direct \"привет \"\n");
        ime.setComposingText("да", 1);
        ime.finishComposingText();
        same("A word left as it is", events(), "direct \"да\"\n");
        ime.setComposingText("ab", 1);
        key(ime, DEL);
        same("Backspace in a word", events(), "");
        key(ime, KeyEvent.KEYCODE_ENTER);
        same("Enter after a word", events(), "direct \"a\\n\"\n");
        key(ime, DEL);
        ime.deleteSurroundingText(2, 0);
        ime.deleteSurroundingTextInCodePoints(1, 0);
        ime.deleteSurroundingText(0, 1);
        same("Backspace", events(), "direct \"\\u{7f}\"\ndirect \"\\u{7f}\\u{7f}\"\ndirect \"\\u{7f}\"\n");
        ime.performEditorAction(EditorInfo.IME_ACTION_UNSPECIFIED);
        ime.performEditorAction(EditorInfo.IME_ACTION_DONE);
        same("Enter button", events(), "direct \"\\n\"\n");
        ime.beginBatchEdit();
        ime.commitText("a", 1);
        ime.commitText("b", 1);
        ime.endBatchEdit();
        same("A batch arrives whole", events(), "direct \"ab\"\n");
        // A hardware keyboard edits the field directly.
        for (int code : new int[]{KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_ENTER, DEL}) {
            editor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, code));
            editor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, code));
        }
        same("Hardware keys", events(), "direct \"a\"\ndirect \"\\n\"\ndirect \"\\u{7f}\"\n");
        if (editor.length() != 0) throw new AssertionError("The terminal field must stay empty");
    }

    private static void check(Editor editor, String expected, String[] last) {
        for (String line : events().split("\n")) if (!line.isEmpty()) last[0] = line;
        same("Draft text", editor.getText().toString().replaceAll("\r\n|[\r\n]", " "), expected);
        same("Draft seen by the app", last[0], "draft \"" + expected + "\"");
    }

    private static void draft(Context context) {
        Editor editor = new Editor(context);
        useDraft(editor, 1, false);
        // requestFocus() in touch mode needs this; otherwise the keyboard is never served.
        if (!editor.isFocusable() || !editor.isFocusableInTouchMode()) throw new AssertionError("Draft cannot take focus");
        EditorInfo info = new EditorInfo();
        InputConnection ime = editor.onCreateInputConnection(info);
        if ((info.inputType & InputType.TYPE_TEXT_FLAG_AUTO_CORRECT) == 0
                || (info.inputType & InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS) != 0
                || (info.imeOptions & EditorInfo.IME_MASK_ACTION) != EditorInfo.IME_ACTION_SEND) {
            throw new AssertionError("Draft must allow suggestions and expose Send");
        }
        String[] last = {""};
        ime.commitText("едаа  с", 1);
        key(ime, DEL);
        check(editor, "едаа  ", last);
        ime.commitText("м", 1);
        check(editor, "едаа  м", last);
        editor.setSelection(2, editor.length());
        key(ime, DEL);
        check(editor, "ед", last);
        ime.commitText("🙂", 1);
        key(ime, DEL);
        check(editor, "ед", last);
        editor.setSelection(0);
        key(ime, KeyEvent.KEYCODE_FORWARD_DEL);
        check(editor, "д", last);
        editor.setSelection(1);
        key(ime, DEL);
        key(ime, DEL);
        check(editor, "", last);

        ime.setComposingText("пример", 1);
        key(ime, DEL);
        check(editor, "приме", last);
        ime.setComposingText("примет", 1);
        ime.finishComposingText();
        check(editor, "примет", last);
        ime.deleteSurroundingTextInCodePoints(6, 0);
        check(editor, "", last);
        ime.setComposingText("при", 1);
        check(editor, "при", last);
        ime.commitText("привет", 1);
        check(editor, "привет", last);
        ime.deleteSurroundingText(1, 0);
        check(editor, "приве", last);
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, DEL));
        ime.sendKeyEvent(new KeyEvent(0, 1, KeyEvent.ACTION_DOWN, DEL, 1));
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, DEL));
        check(editor, "при", last);
        ime.commitText(" один\r\nдва\nтри\r", 1);
        check(editor, "при один два три ", last);
        ime.setSelection(3, 3);
        same("Moving the cursor is not an edit", events(), "");

        ime.performEditorAction(EditorInfo.IME_ACTION_SEND);
        same("Send", events(), "send \"при один два три \"\n");
        for (int repeat = 0; repeat < 2; repeat++) {
            editor.dispatchKeyEvent(new KeyEvent(0, 0, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER, repeat));
        }
        editor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER));
        same("Hardware Enter sends once", events(), "send \"при один два три \"\n");
    }

    private static void code(Context context) {
        Editor editor = new Editor(context);
        useDraft(editor, 5, true);
        InputConnection ime = editor.onCreateInputConnection(new EditorInfo());
        ime.commitText("строка 1\nстрока 2", 1);
        same("Macro code", events(), "macro5 \"строка 1\\nстрока 2\"\n");
        key(ime, DEL);
        same("Backspace in code", events(), "macro5 \"строка 1\\nстрока \"\n");
        editor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER));
        same("Enter adds a line", events(), "macro5 \"строка 1\\nстрока \\n\"\n");
    }
}
