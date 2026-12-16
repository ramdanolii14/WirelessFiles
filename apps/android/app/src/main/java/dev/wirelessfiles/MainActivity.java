package dev.wirelessfiles;

import android.Manifest;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.view.View;
import android.view.WindowManager;

import android.app.NativeActivity;
import android.util.Log;

/**
 * The Activity that hosts the Rust window.
 *
 * android-activity's NativeActivity subclass owns the surface and the native
 * main loop, so this class only tunes the window: immersive, always awake while
 * visible, and it asks for storage access, which a file sharing app needs to
 * read and write files outside its own folder.
 */
public class MainActivity extends NativeActivity {
    private static final String TAG = "WirelessFiles";
    private static final int REQUEST_STORAGE = 1001;

    static {
        // The cdylib built by cargo-ndk. The name has no lib prefix on Android.
        System.loadLibrary("wirelessfiles_android");
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        hideSystemBars();
        requestStorageAccess();
        Log.i(TAG, "activity created");
    }

    /**
     * Ask for broad storage access.
     *
     * Android 11 and newer ignore READ_EXTERNAL_STORAGE for shared folders and
     * require MANAGE_EXTERNAL_STORAGE instead, which opens a system settings
     * screen rather than a dialog. Older releases use the runtime permission.
     * Without this the app can only reach its own private directory, which makes
     * it useless for picking files from Downloads and saving into it.
     */
    private void requestStorageAccess() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            if (!Environment.isExternalStorageManager()) {
                try {
                    android.content.Intent intent = new android.content.Intent(
                            android.provider.Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION);
                    intent.setData(android.net.Uri.parse("package:" + getPackageName()));
                    startActivity(intent);
                } catch (Exception err) {
                    // Some builds do not expose the per app screen. Fall back to
                    // the list of apps that can access all files.
                    try {
                        startActivity(new android.content.Intent(
                                android.provider.Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION));
                    } catch (Exception inner) {
                        Log.w(TAG, "cannot open the storage settings screen", inner);
                    }
                }
            }
        } else if (checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE)
                != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(
                    new String[] {
                            Manifest.permission.READ_EXTERNAL_STORAGE,
                            Manifest.permission.WRITE_EXTERNAL_STORAGE
                    },
                    REQUEST_STORAGE);
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            hideSystemBars();
        }
    }

    /**
     * Forward the system file picker result to the helper, which copies the
     * chosen document and reports its path back to Rust. `NativeActivity` does
     * not implement this itself, so overriding it here is what makes the picker
     * work at all.
     */
    @Override
    protected void onActivityResult(int requestCode, int resultCode, android.content.Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (FilePicker.onActivityResult(this, requestCode, resultCode, data)) {
            Log.i(TAG, "picker result handled");
        }
    }

    /**
     * Immersive full screen. The deprecated flags are kept because the modern
     * WindowInsetsController API needs API 30 and the app supports 26 upward.
     */
    @SuppressWarnings("deprecation")
    private void hideSystemBars() {
        View decor = getWindow().getDecorView();
        decor.setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
    }
}
