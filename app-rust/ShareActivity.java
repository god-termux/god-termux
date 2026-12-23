package dev.gpui.mobile;

import android.app.Activity;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.widget.Toast;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** "Share" target: files go to ~/downloads, then their paths or the shared text to the prompt. */
public final class ShareActivity extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Intent intent = getIntent();
        List<Uri> files = new ArrayList<>();
        String text = null;
        if (state == null) {
            try {
                if (Intent.ACTION_SEND_MULTIPLE.equals(intent.getAction())) {
                    ArrayList<Uri> all = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
                    if (all != null) files.addAll(all);
                } else {
                    Uri one = intent.getParcelableExtra(Intent.EXTRA_STREAM);
                    if (one != null) files.add(one);
                }
                CharSequence shared = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
                if (shared != null) text = shared.toString();
            } catch (RuntimeException ignored) { // Another app controls these extras.
            }
        }
        files.removeAll(Collections.singleton(null));
        if (files.isEmpty()) {
            if (text != null) TerminalActivity.share(text);
            openTerminal(text != null);
            return;
        }
        Toast.makeText(this, "Сохраняю в ~/downloads…", Toast.LENGTH_SHORT).show();
        new Thread(() -> save(files), "share-save").start();
    }

    private void save(List<Uri> files) {
        StringBuilder paths = new StringBuilder();
        String error = null;
        for (Uri uri : files) {
            try {
                paths.append("~/downloads/").append(quote(copy(uri).getName())).append(' ');
            } catch (IOException | RuntimeException e) {
                error = String.valueOf(e.getMessage());
            }
        }
        String failure = error;
        runOnUiThread(() -> {
            if (failure != null) Toast.makeText(this, "Не удалось сохранить: " + failure, Toast.LENGTH_LONG).show();
            if (paths.length() > 0) TerminalActivity.share(paths.toString());
            openTerminal(paths.length() > 0);
        });
    }

    private void openTerminal(boolean show) {
        if (show) startActivity(new Intent(this, TerminalActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        finish();
    }

    private File copy(Uri uri) throws IOException {
        // A file: URI would let another app make us read our own private files.
        if (!"content".equals(uri.getScheme())) throw new IOException("неизвестный источник");
        if ((getPackageName() + ".files").equals(uri.getAuthority())) throw new IOException("файл уже в терминале");
        String name = null;
        try (Cursor c = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) name = c.getString(0);
        } catch (RuntimeException ignored) {
        }
        File dir = new File(getFilesDir(), "home/downloads");
        if (!dir.isDirectory() && !dir.mkdirs()) throw new IOException("нет папки ~/downloads");
        File out = create(dir, clean(name));
        try (InputStream in = getContentResolver().openInputStream(uri); OutputStream to = new FileOutputStream(out)) {
            if (in == null) throw new IOException("файл недоступен");
            byte[] buf = new byte[65536];
            for (int n; (n = in.read(buf)) > 0; ) to.write(buf, 0, n);
        } catch (IOException | RuntimeException e) {
            out.delete();
            throw e;
        }
        return out;
    }

    /** Never overwrites: "a.txt" becomes "a (1).txt". */
    private static File create(File dir, String name) throws IOException {
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name, ext = dot > 0 ? name.substring(dot) : "";
        File file = new File(dir, name);
        for (int i = 1; !file.createNewFile(); i++) file = new File(dir, stem + " (" + i + ")" + ext);
        return file;
    }

    static String clean(String name) {
        if (name == null) return "shared";
        name = name.replaceAll("[/\\p{Cntrl}]", "_").replaceFirst("^\\.+", "");
        if (name.length() > 80) name = name.substring(name.length() - 80);
        return name.trim().isEmpty() ? "shared" : name;
    }

    static String quote(String name) {
        return name.matches("[A-Za-z0-9._+-]+") ? name : "'" + name.replace("'", "'\\''") + "'";
    }
}
