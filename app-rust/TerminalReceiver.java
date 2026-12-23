package dev.gpui.mobile;

import android.content.ActivityNotFoundException;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.webkit.MimeTypeMap;
import android.widget.Toast;

import java.io.File;

/**
 * Requests from this app's own shell: termux-open, termux-setup-storage and termux-reload-settings.
 * Not exported, so other apps cannot send them. The build adds a subclass with the class name
 * that the unmodified Termux scripts expect.
 */
public class TerminalReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context ctx, Intent intent) {
        String action = intent.getAction();
        if (action != null && action.endsWith(".app.reload_style")) {
            if ("storage".equals(intent.getStringExtra(action))) TerminalActivity.requestStorage();
            else TerminalActivity.onServiceAction(TerminalActivity.RELOAD);
            return;
        }
        if (intent.getData() != null) open(ctx, intent);
    }

    static String typeOf(String name) {
        String ext = name.substring(name.lastIndexOf('.') + 1).toLowerCase(java.util.Locale.ROOT);
        String type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
        return type != null ? type : "application/octet-stream";
    }

    private static void open(Context ctx, Intent request) {
        boolean send = Intent.ACTION_SEND.equals(request.getAction());
        String type = request.getStringExtra("content-type");
        Uri data = request.getData();
        Intent out = new Intent(send ? Intent.ACTION_SEND : Intent.ACTION_VIEW);
        String scheme = data.getScheme();
        if (scheme != null && !"file".equals(scheme)) {
            if (send) out.putExtra(Intent.EXTRA_TEXT, data.toString()).setType(type != null ? type : "text/plain");
            else if (type != null) out.setDataAndType(data, type);
            else out.setData(data);
        } else {
            // The script passes a raw path: "#", "?" and "%" in it are ordinary characters.
            String raw = data.toString();
            File file = new File(scheme == null ? raw : Uri.decode(raw.substring("file://".length())));
            if (!file.isFile() || !file.canRead()) {
                Toast.makeText(ctx, "Не могу прочитать " + file, Toast.LENGTH_LONG).show();
                return;
            }
            Uri uri = TerminalFiles.uri(ctx, file);
            if (type == null) type = typeOf(file.getName());
            if (send) {
                out.setType(type).putExtra(Intent.EXTRA_STREAM, uri);
                out.setClipData(ClipData.newRawUri(file.getName(), uri));
            } else {
                out.setDataAndType(uri, type);
            }
            out.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        }
        if (send || request.getBooleanExtra("chooser", false)) out = Intent.createChooser(out, null);
        try {
            ctx.startActivity(out.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (ActivityNotFoundException | SecurityException e) {
            Toast.makeText(ctx, "Нет приложения, чтобы открыть это", Toast.LENGTH_LONG).show();
        }
    }
}
