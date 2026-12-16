package dev.wirelessfiles;

import android.app.Activity;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;
import android.util.Log;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * The system file picker, driven from Rust.
 *
 * Android's Storage Access Framework lives in Java, so the native side calls
 * these static methods with JNI. The dialog is asynchronous: {@link #open}
 * starts it and returns, and the result arrives in {@link #onActivityResult},
 * which MainActivity forwards here. The picked file is then copied into the
 * app cache and its path is handed back to Rust, because the transfer code
 * works with ordinary files and cannot read a {@code content://} URI.
 */
public final class FilePicker {
    private static final String TAG = "WirelessFiles";
    private static final int REQUEST_PICK = 2001;

    /** Larger files are copied in chunks so a big file cannot exhaust memory. */
    private static final int COPY_BUFFER = 64 * 1024;

    private static final AtomicInteger COUNTER = new AtomicInteger();

    private FilePicker() {}

    /**
     * Start the system picker. Multiple files are allowed, which is what a
     * sharing app wants.
     */
    public static void open(Activity activity) {
        try {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
            // Stay in the app's own task so the result comes back here.
            activity.startActivityForResult(intent, REQUEST_PICK);
        } catch (Exception err) {
            Log.w(TAG, "cannot start the picker", err);
            nativeError("cannot open the system file picker: " + err.getMessage());
        }
    }

    /**
     * Handle the picker result. Called by MainActivity.
     *
     * @return true when the result belonged to the picker.
     */
    public static boolean onActivityResult(Activity activity, int requestCode, int resultCode, Intent data) {
        if (requestCode != REQUEST_PICK) {
            return false;
        }
        if (resultCode != Activity.RESULT_OK || data == null) {
            // Cancelling is not an error, so say nothing.
            Log.i(TAG, "picker cancelled");
            return true;
        }
        try {
            if (data.getClipData() != null) {
                int count = data.getClipData().getItemCount();
                for (int i = 0; i < count; i++) {
                    Uri uri = data.getClipData().getItemAt(i).getUri();
                    copyAndReport(activity, uri);
                }
            } else if (data.getData() != null) {
                copyAndReport(activity, data.getData());
            }
        } catch (Exception err) {
            Log.w(TAG, "cannot read the picked file", err);
            nativeError("cannot read the chosen file: " + err.getMessage());
        }
        return true;
    }

    /** Copy one picked document into the cache and report its path. */
    private static void copyAndReport(Activity activity, Uri uri) throws Exception {
        String name = displayName(activity, uri);
        if (name == null || name.isEmpty()) {
            name = "file-" + COUNTER.incrementAndGet();
        }
        // Keep each pick in its own folder so two files with the same name from
        // different folders do not overwrite each other.
        File dir = new File(activity.getCacheDir(), "picked/" + COUNTER.incrementAndGet());
        if (!dir.mkdirs() && !dir.isDirectory()) {
            nativeError("cannot create a place to copy the chosen file");
            return;
        }
        File out = new File(dir, name);

        try (InputStream in = activity.getContentResolver().openInputStream(uri);
             OutputStream os = new FileOutputStream(out)) {
            if (in == null) {
                nativeError("cannot read " + name);
                return;
            }
            byte[] buffer = new byte[COPY_BUFFER];
            int read;
            while ((read = in.read(buffer)) > 0) {
                os.write(buffer, 0, read);
            }
        }
        Log.i(TAG, "picked " + out.getAbsolutePath() + " (" + out.length() + " bytes)");
        nativePicked(out.getAbsolutePath());
    }

    /** The name a document provider shows, falling back to the last path part. */
    private static String displayName(Activity activity, Uri uri) {
        try (Cursor cursor = activity.getContentResolver().query(
                uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (index >= 0) {
                    return cursor.getString(index);
                }
            }
        } catch (Exception err) {
            Log.w(TAG, "cannot read the display name", err);
        }
        String last = uri.getLastPathSegment();
        return last == null ? null : new File(last).getName();
    }

    private static native void nativePicked(String path);

    private static native void nativeError(String message);
}
