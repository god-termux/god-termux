package dev.gpui.mobile;

import android.app.Activity;
import android.content.ClipData;
import android.content.ContentProvider;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ProviderInfo;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;

import java.io.File;
import java.io.FileNotFoundException;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;

/** Shares files and text with the real src/intake.rs. The window is a fake one, nothing is shown. */
final class IntakeTest {
    private static final class Window extends Activity {
        final File files;
        final ContentResolver resolver;
        final ArrayList<Intent> started = new ArrayList<>();
        boolean finished;
        Window(Context base, File files, ContentResolver resolver) {
            attachBaseContext(base);
            this.files = files;
            this.resolver = resolver;
        }
        @Override public File getFilesDir() { return files; }
        @Override public ContentResolver getContentResolver() { return resolver; }
        @Override public String getPackageName() { return "org.test"; }
        @Override public void startActivity(Intent intent) { started.add(intent); }
        @Override public void finish() { finished = true; }
    }

    /** Another app's files: the last part of the path is the shown name. */
    private static final class Source extends ContentProvider {
        File data;
        @Override public boolean onCreate() { return true; }
        @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
            if (uri.getPath().contains("broken")) throw new FileNotFoundException("broken");
            return ParcelFileDescriptor.open(data, ParcelFileDescriptor.MODE_READ_ONLY);
        }
        @Override public Cursor query(Uri uri, String[] columns, String s, String[] a, String o) {
            MatrixCursor cursor = new MatrixCursor(columns);
            cursor.addRow(new Object[]{uri.getLastPathSegment()});
            return cursor;
        }
        @Override public String getType(Uri uri) { return "text/plain"; }
        @Override public Uri insert(Uri uri, ContentValues v) { return null; }
        @Override public int delete(Uri uri, String s, String[] a) { return 0; }
        @Override public int update(Uri uri, ContentValues v, String s, String[] a) { return 0; }
    }

    private static void same(String what, Object actual, Object expected) { EditorTest.same(what, "" + actual, "" + expected); }

    private static final class Done extends RuntimeException { }

    private static void waitFor(Window window) {
        Handler main = new Handler(Looper.getMainLooper());
        long end = System.currentTimeMillis() + 10_000;
        main.post(new Runnable() {
            @Override public void run() {
                if (window.finished) throw new Done();
                if (System.currentTimeMillis() > end) throw new AssertionError("The share window never closed");
                main.postDelayed(this, 10);
            }
        });
        try { Looper.loop(); } catch (Done expected) { }
    }

    static void run(Context context, ContentResolver resolver, java.util.function.BiConsumer<String, ContentProvider> add) throws Exception {
        File files = Files.createTempDirectory(new File(System.getenv("TMPDIR")).toPath(), "intake").toFile();
        Source source = new Source();
        source.data = new File(files, "source");
        byte[] bytes = new byte[200_000];
        for (int i = 0; i < bytes.length; i++) bytes[i] = (byte) (i * 31);
        Files.write(source.data.toPath(), bytes);
        for (String authority : new String[]{"other.app", "org.test.files"}) {
            ProviderInfo info = new ProviderInfo();
            info.authority = authority;
            info.exported = true;
            Source provider = authority.equals("other.app") ? source : new Source();
            provider.attachInfo(context, info);
            add.accept(authority, provider);
        }
        try {
            share(context, files, resolver, bytes);
            open(context, files, resolver, source.data);
        } finally {
            try (java.util.stream.Stream<java.nio.file.Path> all = Files.walk(files.toPath())) {
                all.sorted(java.util.Comparator.reverseOrder()).forEach(path -> path.toFile().delete());
            }
        }
    }

    private static void share(Context context, File files, ContentResolver resolver, byte[] bytes) throws Exception {
        Window window = new Window(context, files, resolver);
        Rust.on("share", window, new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_TEXT, "привет"), 0);
        same("Shared text", EditorTest.events(), "share \"привет\"\n");
        same("Opened window", window.started.get(0).getComponent().getClassName(), "dev.gpui.mobile.TerminalActivity");
        same("Closed", window.finished, true);

        window = new Window(context, files, resolver);
        Rust.on("share", window, new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_TEXT, "привет"), 1);
        same("A restored window shares nothing", EditorTest.events() + window.started + window.finished, "[]true");

        window = new Window(context, files, resolver);
        Rust.on("share", window, new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, "not a uri"), 0);
        same("Rubbish", EditorTest.events() + window.started + window.finished, "[]true");

        window = new Window(context, files, resolver);
        ArrayList<Uri> all = new ArrayList<>(Arrays.asList(Uri.parse("content://other.app/1/a.txt"), null,
                Uri.parse("content://other.app/2/a.txt"), Uri.parse("content://other.app/3/мой файл"),
                Uri.fromFile(new File(files, "source"))));
        Rust.on("share", window, new Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, all), 0);
        waitFor(window);
        same("Shared files", EditorTest.events(), "toast \"Сохраняю в ~/downloads…\"\n"
                + "toast \"Не удалось сохранить: неизвестный источник\"\n"
                + "share \"~/downloads/a.txt ~/downloads/'a (1).txt' ~/downloads/'мой файл' \"\n");
        for (String name : new String[]{"a.txt", "a (1).txt", "мой файл"}) {
            same(name, Arrays.equals(bytes, Files.readAllBytes(new File(files, "home/downloads/" + name).toPath())), true);
        }

        for (String[] bad : new String[][]{{"content://org.test.files/x", "файл уже в терминале"}, {"content://other.app/broken", "файл недоступен"}}) {
            window = new Window(context, files, resolver);
            Rust.on("share", window, new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, Uri.parse(bad[0])), 0);
            waitFor(window);
            same(bad[0], EditorTest.events() + window.started,
                    "toast \"Сохраняю в ~/downloads…\"\ntoast \"Не удалось сохранить: " + bad[1] + "\"\n[]");
        }
        same("Nothing left from failures", new File(files, "home/downloads").list().length, 3);
    }

    private static Intent opened(Context context, File files, ContentResolver resolver, Intent request) {
        Window window = new Window(context, files, resolver);
        Rust.on("receive", window, request, 0);
        return window.started.isEmpty() ? null : window.started.get(0);
    }

    private static void open(Context context, File files, ContentResolver resolver, File file) throws Exception {
        File odd = new File(files, "a#1?%20.txt");
        Files.copy(file.toPath(), odd.toPath());
        Intent out = opened(context, files, resolver, new Intent(Intent.ACTION_VIEW, Uri.parse(odd.getPath())));
        same("View", out.getAction() + " " + out.getData().getAuthority() + " " + out.getData().getPath() + " " + out.getType(),
                Intent.ACTION_VIEW + " org.test.files " + odd + " text/plain");
        same("Access", out.getFlags(), Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);

        out = opened(context, files, resolver, new Intent(Intent.ACTION_SEND, Uri.parse(odd.getPath())).putExtra("content-type", "a/b"));
        same("Chooser", out.getAction(), Intent.ACTION_CHOOSER);
        Intent send = out.getParcelableExtra(Intent.EXTRA_INTENT);
        ClipData clip = send.getClipData();
        same("Send", send.getAction() + " " + send.getType() + " " + ((Uri) send.getParcelableExtra(Intent.EXTRA_STREAM)).getPath()
                + " " + clip.getItemAt(0).getUri().getPath(), Intent.ACTION_SEND + " a/b " + odd + " " + odd);

        out = opened(context, files, resolver, new Intent(Intent.ACTION_VIEW, Uri.parse("https://a.b/c")));
        same("Link", out.getDataString() + out.getType(), "https://a.b/cnull");
        out = opened(context, files, resolver, new Intent(Intent.ACTION_VIEW, Uri.parse("https://a.b/c")).putExtra("chooser", true));
        same("Link with a choice", out.getAction(), Intent.ACTION_CHOOSER);
        same("Quiet", EditorTest.events(), "");

        same("Missing file", opened(context, files, resolver, new Intent(Intent.ACTION_VIEW, Uri.parse("/нет"))), null);
        same("Missing file is reported", EditorTest.events(), "toast \"Не могу прочитать /нет\"\n");
        String reload = "org.test.app.reload_style";
        opened(context, files, resolver, new Intent(reload));
        opened(context, files, resolver, new Intent(reload).putExtra(reload, "storage"));
        same("Settings and storage", EditorTest.events(), "action 3\nstorage\n");
    }
}
