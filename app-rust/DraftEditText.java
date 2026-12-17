package dev.gpui.mobile;

import android.content.Context;
import android.text.InputFilter;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.widget.EditText;

/** Backing editor for the draft painted by GPUI. */
final class DraftEditText extends EditText {
    DraftEditText(Context context) {
        // Zero style: the themed EditText drawables crash the headless test VM on this phone.
        super(context, null, 0);
        // These come from editTextStyle. Without them requestFocus() fails in touch mode
        // and the input method refuses to serve the editor.
        setFocusable(true);
        setFocusableInTouchMode(true);
        setClickable(true);
        setSingleLine(true);
        setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT);
        setImeOptions(EditorInfo.IME_ACTION_SEND | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_NO);
        // A clipboard suggestion may contain several lines, even in a single-line
        // editor. Only the explicit Send action should create a shell return.
        setFilters(new InputFilter[] { (source, start, end, dest, dstart, dend) -> {
            for (int i = start; i < end; i++) {
                if (source.charAt(i) == '\n' || source.charAt(i) == '\r') {
                    return source.subSequence(start, end).toString()
                            .replace("\r\n", " ").replace('\r', ' ').replace('\n', ' ');
                }
            }
            return null;
        } });
    }

    private InputFilter[] singleLineFilters;

    void setMultilineMode(boolean enabled) {
        if (enabled == (singleLineFilters != null)) return;
        if (enabled) singleLineFilters = getFilters();
        setSingleLine(!enabled);
        setInputType(InputType.TYPE_CLASS_TEXT | (enabled
                ? InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                : InputType.TYPE_TEXT_FLAG_AUTO_CORRECT));
        setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI | (enabled
                ? EditorInfo.IME_ACTION_NONE : EditorInfo.IME_ACTION_SEND));
        setFilters(enabled ? new InputFilter[0] : singleLineFilters);
        if (!enabled) singleLineFilters = null;
    }

    boolean handleDelete(KeyEvent event) {
        int code = event.getKeyCode();
        if (code != KeyEvent.KEYCODE_DEL && code != KeyEvent.KEYCODE_FORWARD_DEL) return false;
        // Keep selection, composing spans and the TextWatcher on the same edit path.
        // Consume both halves even at the boundary so DEL never falls through to GPUI.
        dispatchKeyEvent(event);
        return true;
    }

    @Override public InputConnection onCreateInputConnection(EditorInfo info) {
        InputConnection target = super.onCreateInputConnection(info);
        if (target == null) return null;
        return new InputConnectionWrapper(target, false) {
            @Override public boolean sendKeyEvent(KeyEvent event) {
                // The default implementation posts to the window, where NativeActivity
                // can delete from the Rust preview without changing the Android text.
                return handleDelete(event) || super.sendKeyEvent(event);
            }
        };
    }
}
