package io.github.ninjakasav.kokum.trial;

import android.app.ForegroundServiceStartNotAllowedException;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.util.Log;
import android.view.KeyEvent;

/**
 * Headphones want to play while PlaybackService is gone: after a long pause, or because Android has ended
 * the app. Android remembers whose music was the last. While the service is there, it gets the buttons itself.
 */
public final class MediaButton extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (!Intent.ACTION_MEDIA_BUTTON.equals(intent.getAction()) || !plays(key(intent))) {
            return;
        }
        Log.i("kokum", "headphones want to play");
        Intent service = new Intent(context, PlaybackService.class).setAction(PlaybackService.RESUME);
        try {
            context.startForegroundService(service);
        } catch (IllegalStateException e) {
            // Android allows it after a real button.
            if (Build.VERSION.SDK_INT >= 31 && e instanceof ForegroundServiceStartNotAllowedException) {
                Log.w("kokum", "Android doesn't let Kokum play: " + e.getMessage());
            } else {
                throw e;
            }
        }
    }

    @SuppressWarnings("deprecation")
    private static KeyEvent key(Intent intent) {
        return Build.VERSION.SDK_INT >= 33
                ? intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT, KeyEvent.class)
                : intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT);
    }

    private static boolean plays(KeyEvent key) {
        if (key == null || key.getAction() != KeyEvent.ACTION_DOWN || key.getRepeatCount() > 0) {
            return false;
        }
        int code = key.getKeyCode();
        return code == KeyEvent.KEYCODE_MEDIA_PLAY || code == KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
                || code == KeyEvent.KEYCODE_HEADSETHOOK;
    }
}
