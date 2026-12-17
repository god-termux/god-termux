package dev.gpui.mobile;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.graphics.drawable.Icon;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;

import dev.godtermux.rust.R;

/** Foreground service keeping terminal PTY sessions alive in the background with a persistent notification. */
public final class TerminalService extends Service {
    public static final int NOTIFICATION_ID = 1337;
    public static final String CHANNEL_ID = "god_termux_rust_session";
    public static final String ACTION_STOP_SERVICE = "dev.godtermux.rust.STOP_SERVICE";
    public static final String ACTION_WAKE_LOCK = "dev.godtermux.rust.WAKE_LOCK";
    public static final String ACTION_WAKE_UNLOCK = "dev.godtermux.rust.WAKE_UNLOCK";

    private static final Object LOCK = new Object();
    private static volatile TerminalService sInstance;
    private static volatile int sSessionCount = 1;
    private static volatile boolean sWakeLockRequested = false;

    private PowerManager.WakeLock wakeLock;
    private WifiManager.WifiLock wifiLock;

    static void start(Context ctx) {
        if (ctx == null) return;
        Intent intent = new Intent(ctx, TerminalService.class);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                ctx.startForegroundService(intent);
            } else {
                ctx.startService(intent);
            }
        } catch (RuntimeException ignored) {
        }
    }

    static void stop(Context ctx) {
        TerminalService svc = sInstance;
        if (svc != null) {
            svc.stopFromCaller();
            return;
        }
        if (ctx != null) {
            try {
                ctx.stopService(new Intent(ctx, TerminalService.class));
            } catch (RuntimeException ignored) {
            }
        }
    }

    static void update(int sessionCount, boolean wakeLockHeld) {
        sSessionCount = Math.max(0, sessionCount);
        sWakeLockRequested = wakeLockHeld;
        TerminalService svc = sInstance;
        if (svc == null) return;
        synchronized (LOCK) {
            if (wakeLockHeld && svc.wakeLock == null) {
                svc.acquireWakeLockLocked();
            } else if (!wakeLockHeld && (svc.wakeLock != null || svc.wifiLock != null)) {
                svc.releaseWakeLockLocked();
            }
            svc.refreshNotificationLocked();
        }
    }

    static boolean toggleWakeLock() {
        TerminalService svc = sInstance;
        synchronized (LOCK) {
            if (svc == null) {
                sWakeLockRequested = !sWakeLockRequested;
                return sWakeLockRequested;
            }
            if (svc.wakeLock != null) {
                svc.releaseWakeLockLocked();
                sWakeLockRequested = false;
            } else {
                svc.acquireWakeLockLocked();
                sWakeLockRequested = svc.wakeLock != null;
            }
            svc.refreshNotificationLocked();
            return sWakeLockRequested;
        }
    }

    static boolean isWakeLockHeld() {
        TerminalService svc = sInstance;
        synchronized (LOCK) {
            if (svc == null) {
                return sWakeLockRequested;
            }
            return svc.wakeLock != null;
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        synchronized (LOCK) {
            sInstance = this;
            ensureNotificationChannel();
            if (sWakeLockRequested) {
                acquireWakeLockLocked();
            }
            startForeground(NOTIFICATION_ID, buildNotificationLocked());
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        synchronized (LOCK) {
            ensureNotificationChannel();
            startForeground(NOTIFICATION_ID, buildNotificationLocked());

            String action = intent != null ? intent.getAction() : null;
            if (ACTION_STOP_SERVICE.equals(action)) {
                sWakeLockRequested = false;
                releaseWakeLockLocked();
                stopForeground(STOP_FOREGROUND_REMOVE);
                stopSelf();
                TerminalActivity.onServiceAction(0);
                return START_NOT_STICKY;
            } else if (ACTION_WAKE_LOCK.equals(action)) {
                sWakeLockRequested = true;
                acquireWakeLockLocked();
                refreshNotificationLocked();
            } else if (ACTION_WAKE_UNLOCK.equals(action)) {
                sWakeLockRequested = false;
                releaseWakeLockLocked();
                refreshNotificationLocked();
            }
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        synchronized (LOCK) {
            releaseWakeLockLocked();
            stopForeground(STOP_FOREGROUND_REMOVE);
            if (sInstance == this) {
                sInstance = null;
            }
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void stopFromCaller() {
        synchronized (LOCK) {
            sWakeLockRequested = false;
            releaseWakeLockLocked();
            stopForeground(STOP_FOREGROUND_REMOVE);
            stopSelf();
        }
    }

    private void ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return;
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (nm == null) return;
        NotificationChannel ch = new NotificationChannel(
                CHANNEL_ID,
                "god-termux (GPUI)",
                NotificationManager.IMPORTANCE_LOW
        );
        ch.setDescription("Active terminal sessions");
        ch.setShowBadge(false);
        nm.createNotificationChannel(ch);
    }

    private void refreshNotificationLocked() {
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (nm != null) {
            nm.notify(NOTIFICATION_ID, buildNotificationLocked());
        }
    }

    @SuppressWarnings("deprecation")
    private void acquireWakeLockLocked() {
        try {
            if (wakeLock == null) {
                PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
                if (pm != null) {
                    PowerManager.WakeLock wl = pm.newWakeLock(
                            PowerManager.PARTIAL_WAKE_LOCK,
                            "godtermux_rust:service-wakelock"
                    );
                    wl.setReferenceCounted(false);
                    wl.acquire();
                    wakeLock = wl;
                }
            }
        } catch (RuntimeException ignored) {
        }

        try {
            if (wifiLock == null) {
                WifiManager wm = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
                if (wm != null) {
                    WifiManager.WifiLock fl = wm.createWifiLock(
                            WifiManager.WIFI_MODE_FULL_HIGH_PERF,
                            "godtermux_rust:wifi-wakelock"
                    );
                    fl.setReferenceCounted(false);
                    fl.acquire();
                    wifiLock = fl;
                }
            }
        } catch (RuntimeException ignored) {
        }
    }

    private void releaseWakeLockLocked() {
        if (wakeLock != null) {
            try {
                if (wakeLock.isHeld()) wakeLock.release();
            } catch (RuntimeException ignored) {
            }
            wakeLock = null;
        }
        if (wifiLock != null) {
            try {
                if (wifiLock.isHeld()) wifiLock.release();
            } catch (RuntimeException ignored) {
            }
            wifiLock = null;
        }
    }

    private Notification buildNotificationLocked() {
        boolean wakeHeld = wakeLock != null;
        int flags = PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE;

        Intent openIntent = new Intent(this, TerminalActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent contentIntent = PendingIntent.getActivity(this, 0, openIntent, flags);

        String text = "Сеансов: " + sSessionCount + (wakeHeld ? " (wake lock held)" : "");

        String wakeAction = wakeHeld ? ACTION_WAKE_UNLOCK : ACTION_WAKE_LOCK;
        String wakeTitle = wakeHeld ? "Release wake lock" : "Wake lock";
        int wakeIcon = wakeHeld ? android.R.drawable.ic_lock_idle_lock : android.R.drawable.ic_lock_lock;
        PendingIntent wakePending = PendingIntent.getService(
                this,
                1,
                new Intent(this, TerminalService.class).setAction(wakeAction),
                flags
        );

        PendingIntent exitPending = PendingIntent.getService(
                this,
                2,
                new Intent(this, TerminalService.class).setAction(ACTION_STOP_SERVICE),
                flags
        );

        Notification.Builder builder = new Notification.Builder(this, CHANNEL_ID)
                .setContentTitle("god-termux (GPUI)")
                .setContentText(text)
                .setSmallIcon(R.drawable.ic_service_notification)
                .setColor(0xFF7AA7FF)
                .setOngoing(true)
                .setShowWhen(false)
                .setContentIntent(contentIntent)
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(this, wakeIcon),
                        wakeTitle,
                        wakePending
                ).build())
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(this, android.R.drawable.ic_delete),
                        "Exit",
                        exitPending
                ).build());

        return builder.build();
    }
}
