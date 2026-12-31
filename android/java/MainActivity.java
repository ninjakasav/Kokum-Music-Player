package io.github.ninjakasav.kokum.trial;

import android.app.NativeActivity;
import android.graphics.Insets;
import android.os.Build;
import android.os.Bundle;
import android.view.WindowInsets;
import android.view.WindowManager.LayoutParams;

/** Kokum's screen. What it shows comes from Rust. */
public class MainActivity extends NativeActivity {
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
