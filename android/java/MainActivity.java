package io.github.ninjakasav.kokum.trial;

import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.view.WindowInsets;
import android.view.WindowManager.LayoutParams;

/** Kokum's screen. What it shows comes from Rust. */
public class MainActivity extends NativeActivity {
    /** The one that the user sees, if any. */
    private static MainActivity shown;
    /** Once is enough until the next start. */
    private static boolean asked;

    /** Asks whether Kokum may show how far copying is, if the user can see the question. On the main thread. */
    static void askForNotifications() {
        String permission = "android.permission.POST_NOTIFICATIONS";
        if (Build.VERSION.SDK_INT < 33 || shown == null || asked
                || shown.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
                // The user has refused already.
                || shown.shouldShowRequestPermissionRationale(permission)) {
            return;
        }
        asked = true;
        shown.requestPermissions(new String[] {permission}, 2);
    }

    private static final String LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK";
    private static final int ABOUT_LOCAL_NETWORK = 1;

    /** From Rust: lets Android ask about the local network, or opens its settings for Kokum. */
    static void askForLocalNetwork(boolean inSettings) {
        new Handler(Looper.getMainLooper()).post(() -> {
            if (shown == null) {
                return;
            }
            if (inSettings) {
                shown.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                        Uri.fromParts("package", shown.getPackageName(), null)));
            } else {
                shown.requestPermissions(new String[] {LOCAL_NETWORK}, ABOUT_LOCAL_NETWORK);
            }
        });
    }

    /** Since Android 17, an app may only talk to servers in the local network once the user allows it. */
    private boolean mayUseLocalNetwork() {
        return Build.VERSION.SDK_INT < 37 || checkSelfPermission(LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED;
    }

    private static native void localNetwork(boolean allowed);

    /** After a question; `again` is whether Android would ask once more. */
    private static native void localNetworkAnswered(boolean allowed, boolean again);

    @Override
    public void onRequestPermissionsResult(int about, String[] permissions, int[] answers) {
        super.onRequestPermissionsResult(about, permissions, answers);
        if (about == ABOUT_LOCAL_NETWORK) {
            // Without an answer, it was interrupted.
            boolean again = answers.length == 0 || shouldShowRequestPermissionRationale(LOCAL_NETWORK);
            localNetworkAnswered(mayUseLocalNetwork(), again);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        shown = this;
        // The user may come from Android's settings.
        localNetwork(mayUseLocalNetwork());
    }

    @Override
    protected void onPause() {
        shown = null;
        super.onPause();
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Network.watch(getApplicationContext());
        localNetwork(mayUseLocalNetwork());
        // NativeActivity has just replaced what the manifest says, and then the keyboard may open at once.
        getWindow().setSoftInputMode(
                LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN | LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
    }

    /** From Rust: what the system's bars cover at the top, left, bottom and right, also while they are hidden. */
    int[] bars() {
        if (Build.VERSION.SDK_INT < 30) {
            return new int[4];
        }
        Insets bars = getWindowManager().getCurrentWindowMetrics().getWindowInsets().getInsetsIgnoringVisibility(
                WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
        return new int[] {bars.top, bars.left, bars.bottom, bars.right};
    }
}
