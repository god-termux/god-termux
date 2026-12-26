package dev.gpui.mobile;

import android.app.Application;
import android.app.Instrumentation;
import android.content.ContentProvider;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.pm.ProviderInfo;
import android.database.Cursor;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.os.Looper;
import android.text.method.TextKeyListener;

import java.lang.ref.WeakReference;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.HashMap;

/** app_process entry point. All framework overrides live only in this short-lived VM. */
public final class HeadlessTest {
    private static void set(Object obj, String name, Object value) throws ReflectiveOperationException {
        Field field = obj.getClass().getDeclaredField(name);
        field.setAccessible(true);
        field.set(obj, value);
    }

    // A shell VM has no ActivityManager registration for providers or observers.
    // Supply empty preferences locally so EditText never needs system settings.
    private static final class Settings extends ContentProvider {
        public boolean onCreate() { return true; }
        public Cursor query(Uri u, String[] p, String s, String[] a, String o) { return null; }
        public Uri insert(Uri u, ContentValues v) { return null; }
        public int delete(Uri u, String s, String[] a) { return 0; }
        public int update(Uri u, ContentValues v, String s, String[] a) { return 0; }
        public String getType(Uri u) { return null; }
        public Bundle call(String method, String arg, Bundle extras) {
            Bundle result = new Bundle();
            if (method.startsWith("LIST")) result.putSerializable("value", new HashMap<String, String>());
            return result;
        }
    }

    @SuppressWarnings("deprecation")
    private static Context setup() throws Exception {
        if (Looper.getMainLooper() == null) Looper.prepareMainLooper();
        Class<?> activityThread = Class.forName("android.app.ActivityThread");
        Object thread = activityThread.getMethod("systemMain").invoke(null);
        Context system = (Context) activityThread.getMethod("getSystemContext").invoke(thread);
        Context shell = system.createPackageContext("com.android.shell", 0);
        Class<?> mock = Class.forName("android.test.mock.MockContentResolver");
        ContentResolver resolver = (ContentResolver) mock.getConstructor(Context.class).newInstance(shell);
        Settings settings = new Settings();
        ProviderInfo info = new ProviderInfo();
        info.authority = "settings";
        settings.attachInfo(shell, info);
        mock.getMethod("addProvider", String.class, ContentProvider.class).invoke(resolver, info.authority, settings);
        Context context = new ContextWrapper(shell) {
            @Override public ContentResolver getContentResolver() { return resolver; }
        };
        set(thread, "mInitialApplication", Instrumentation.newApplication(Application.class, context));
        if (Typeface.DEFAULT == null) {
            Method fonts = Typeface.class.getDeclaredMethod("loadPreinstalledSystemFontMap");
            fonts.setAccessible(true);
            fonts.invoke(null);
        }
        TextKeyListener listener = TextKeyListener.getInstance();
        set(listener, "mPrefsInited", true);
        set(listener, "mResolver", new WeakReference<>(resolver));
        return context;
    }

    public static void main(String[] args) {
        try {
            Context context = setup();
            EditorTest.run(context);
            ContentResolver resolver = context.getContentResolver();
            Method add = resolver.getClass().getMethod("addProvider", String.class, ContentProvider.class);
            IntakeTest.run(context, resolver, (name, provider) -> {
                try { add.invoke(resolver, name, provider); } catch (ReflectiveOperationException e) { throw new AssertionError(e); }
            });
            WebTest.run();
            System.out.println("PASS: Android input");
            System.exit(0);
        } catch (Throwable error) {
            error.printStackTrace(System.err);
            System.exit(1);
        }
    }
}
