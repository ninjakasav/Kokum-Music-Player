package io.github.ninjakasav.kokum.trial;

import android.app.NativeActivity;
import android.os.Bundle;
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
}
