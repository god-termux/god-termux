package dev.gpui.mobile;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.util.Base64;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.Map;

/**
 * Lets adb shell test the app without its screen: {@code content read} runs a command or reads a file,
 * {@code content write} stores one. Built only with GODTTY_TEST=1, the manifest admits only adb shell.
 */
public final class TestProvider extends ContentProvider {
    @Override public boolean onCreate() { return true; }

    /** URI path: {@code /arch|sh|file/<base64url of the command or the path>}. */
    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        String kind = uri.getPathSegments().get(0);
        String text = new String(Base64.decode(uri.getPathSegments().get(1), Base64.URL_SAFE));
        if ("file".equals(kind)) return ParcelFileDescriptor.open(new File(text), ParcelFileDescriptor.parseMode(mode));
        try {
            ParcelFileDescriptor[] pipe = ParcelFileDescriptor.createPipe();
            Process process = start("arch".equals(kind), text);
            new Thread(() -> copy(process, pipe[1]), "test").start();
            return pipe[0];
        } catch (IOException e) {
            throw new FileNotFoundException(e.toString());
        }
    }

    private Process start(boolean arch, String command) throws IOException {
        String files = "/data/data/" + getContext().getPackageName() + "/files", prefix = files + "/usr";
        String bash = prefix + "/bin/bash";
        ProcessBuilder builder = arch
                ? new ProcessBuilder(bash, prefix + "/bin/garch", "run", "/bin/bash", "-c", command)
                : new ProcessBuilder(bash, "-c", command);
        Map<String, String> env = builder.environment();
        env.remove("LD_LIBRARY_PATH");
        env.put("HOME", files + "/home");
        env.put("PREFIX", prefix);
        env.put("PATH", prefix + "/bin:/system/bin");
        env.put("TMPDIR", prefix + "/tmp");
        env.put("LANG", "en_US.UTF-8");
        env.put("TERM", "xterm-256color");
        env.put("APP_LIBS", getContext().getApplicationInfo().nativeLibraryDir);
        return builder.directory(new File(files + "/home")).redirectErrorStream(true)
                .redirectInput(new File("/dev/null")).start();
    }

    private static void copy(Process process, ParcelFileDescriptor to) {
        try (InputStream in = process.getInputStream();
             OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(to)) {
            byte[] buffer = new byte[65536];
            for (int n; (n = in.read(buffer)) > 0; ) out.write(buffer, 0, n);
            out.write(("[код " + process.waitFor() + "]\n").getBytes());
        } catch (IOException | InterruptedException e) {
            process.destroy(); // the reader has gone away
        }
    }

    @Override public Cursor query(Uri uri, String[] p, String s, String[] a, String o) { return null; }
    @Override public String getType(Uri uri) { return null; }
    @Override public Uri insert(Uri uri, ContentValues values) { return null; }
    @Override public int delete(Uri uri, String selection, String[] args) { return 0; }
    @Override public int update(Uri uri, ContentValues v, String selection, String[] args) { return 0; }
}
