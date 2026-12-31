package io.github.ninjakasav.kokum.trial;

import android.app.NativeActivity;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.os.Build;
import android.os.Bundle;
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

    @Override
    protected void onResume() {
        super.onResume();
        shown = this;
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
