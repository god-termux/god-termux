package dev.gpui.mobile;

import android.content.Context;
import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.widget.EditText;

/** The invisible text field that the keyboard types into. What the text means is up to src/editor.rs. */
final class Editor extends EditText {
    /** Zero style: the themed drawables crash the headless test VM. */
    Editor(Context context) { super(context, null, 0); }

    @Override public void onEndBatchEdit() { super.onEndBatchEdit(); Rust.on("edited", this, null, 0); }
    @Override protected void onSelectionChanged(int start, int end) {
        super.onSelectionChanged(start, end);
        Rust.on("selected", this, null, 0);
    }
    @Override public boolean dispatchKeyEvent(KeyEvent e) { return Rust.on("editor key", this, e, 0) || super.dispatchKeyEvent(e); }

    @Override public InputConnection onCreateInputConnection(EditorInfo info) {
        InputConnection target = super.onCreateInputConnection(info);
        return target == null ? null : new InputConnectionWrapper(target, false) {
            @Override public boolean sendKeyEvent(KeyEvent e) {
                return Rust.on("ime key", Editor.this, e, 0) || super.sendKeyEvent(e);
            }
            @Override public boolean performEditorAction(int action) {
                return Rust.on("ime action", Editor.this, null, action) || super.performEditorAction(action);
            }
            @Override public boolean deleteSurroundingText(int before, int after) {
                return Rust.on("ime delete", Editor.this, null, before) || super.deleteSurroundingText(before, after);
            }
            @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                return Rust.on("ime delete", Editor.this, null, before) || super.deleteSurroundingTextInCodePoints(before, after);
            }
        };
    }
}
