package dev.gpui.mobile;

import android.content.Context;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;

/** Run on the Android UI thread with a context. No window or real keyboard required. */
public final class DraftEditTextTest {
    private static void key(InputConnection ime, int code) {
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, code));
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, code));
    }

    private static void check(DraftEditText editor, String preview, String expected) {
        if (!expected.contentEquals(editor.getText()) || !expected.equals(preview)) {
            throw new AssertionError("Expected [" + expected + "], got [" + editor.getText()
                    + "] and preview [" + preview + "]");
        }
    }

    public static void run(Context context) {
        DraftEditText editor = new DraftEditText(context);
        // requestFocus() in touch mode needs this; otherwise the keyboard is never served.
        if (!editor.isFocusable() || !editor.isFocusableInTouchMode()) {
            throw new AssertionError("Draft editor cannot take focus");
        }
        String[] preview = {""};
        editor.addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            public void onTextChanged(CharSequence s, int start, int before, int count) {}
            public void afterTextChanged(Editable text) { preview[0] = text.toString(); }
        });
        EditorInfo info = new EditorInfo();
        InputConnection ime = editor.onCreateInputConnection(info);
        if ((info.inputType & InputType.TYPE_TEXT_FLAG_AUTO_CORRECT) == 0
                || (info.inputType & InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS) != 0
                || (info.imeOptions & EditorInfo.IME_MASK_ACTION) != EditorInfo.IME_ACTION_SEND) {
            throw new AssertionError("Draft must allow suggestions and expose Send");
        }
        ime.commitText("едаа  с", 1);
        key(ime, KeyEvent.KEYCODE_DEL);
        check(editor, preview[0], "едаа  ");
        ime.commitText("м", 1);
        check(editor, preview[0], "едаа  м");

        editor.setSelection(2, editor.length());
        key(ime, KeyEvent.KEYCODE_DEL);
        check(editor, preview[0], "ед");
        ime.commitText("🙂", 1);
        key(ime, KeyEvent.KEYCODE_DEL);
        check(editor, preview[0], "ед");
        editor.setSelection(0);
        key(ime, KeyEvent.KEYCODE_FORWARD_DEL);
        check(editor, preview[0], "д");
        editor.setSelection(1);
        key(ime, KeyEvent.KEYCODE_DEL);
        key(ime, KeyEvent.KEYCODE_DEL);
        check(editor, preview[0], "");

        ime.setComposingText("пример", 1);
        key(ime, KeyEvent.KEYCODE_DEL);
        check(editor, preview[0], "приме");
        ime.setComposingText("примет", 1);
        ime.finishComposingText();
        check(editor, preview[0], "примет");
        ime.deleteSurroundingTextInCodePoints(6, 0);
        check(editor, preview[0], "");

        ime.setComposingText("при", 1);
        ime.setComposingText("прив", 1);
        ime.commitText("привет", 1);
        check(editor, preview[0], "привет");
        ime.deleteSurroundingText(1, 0);
        check(editor, preview[0], "приве");
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL));
        ime.sendKeyEvent(new KeyEvent(0, 1, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL, 1));
        ime.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL));
        check(editor, preview[0], "при");
        ime.setComposingText("вет", 1);
        editor.setText("");
        editor.setSelection(0);
        ime = editor.onCreateInputConnection(new EditorInfo());
        ime.commitText("я", 1);
        check(editor, preview[0], "я");
        ime.commitText(" один\r\nдва\nтри\r", 1);
        check(editor, preview[0], "я один два три ");
        if (editor.handleDelete(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A))) {
            throw new AssertionError("Ordinary keys must pass through");
        }
        editor.handleDelete(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL));
        editor.handleDelete(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL));
        check(editor, preview[0], "я один два три");
        editor.setMultilineMode(true);
        editor.setText("");
        ime = editor.onCreateInputConnection(new EditorInfo());
        ime.commitText("строка 1\nстрока 2", 1);
        check(editor, preview[0], "строка 1\nстрока 2");
        editor.setMultilineMode(false);
        editor.setText("");
        ime = editor.onCreateInputConnection(new EditorInfo());
        ime.commitText("один\nдва", 1);
        check(editor, preview[0], "один два");
    }
}
