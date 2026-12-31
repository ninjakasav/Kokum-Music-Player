package io.github.ninjakasav.kokum.trial;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;

/**
 * Keeps the app alive while music plays, and shows it to Android: the lock screen, headphones and other
 * apps that make sound. What plays is decided in Rust; see background.rs.
 */
public final class PlaybackService extends Service {
    /** Play on where the music ended. */
    static final String RESUME = "resume";
    private static final String CHANNEL = "playback";
    private static final int NOTIFICATION = 1;
    /** After so long a pause, Android may end the app. */
    private static final long PATIENCE_MS = 10 * 60 * 1000;

    static {
        // The screen has loaded it, but its functions are only found once Java has, too.
        System.loadLibrary("kokum_android");
    }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable giveUp = this::stopSelf;
    private MediaSession session;
    private PowerManager.WakeLock awake;
    private AudioManager audio;
    private AudioFocusRequest focus;
    private boolean focused;
    private boolean playing;
    /** Another app has interrupted the music, and it goes on afterwards. */
    private boolean interrupted;
    private String coverPath;
    private Bitmap cover;

    private final BroadcastReceiver unplugged = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            pause();
        }
    };

    private static native void created(PlaybackService service);

    private static native void destroyed();

    /** There may be no screen, and the process may be new. */
    private static native void resume(Context app, String folder);

    private static native void pause();

    private static native void play();

    private static native void next();

    private static native void previous();

    private static native void seek(long ms);

    @Override
    public void onCreate() {
        super.onCreate();
        audio = getSystemService(AudioManager.class);
        AudioAttributes music = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build();
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(music)
                .setOnAudioFocusChangeListener(this::focusChanged, main)
                .build();
        awake = getSystemService(PowerManager.class)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "kokum:playback");
        awake.setReferenceCounted(false);
        getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW));
        session = new MediaSession(this, "Kokum");
        session.setCallback(new Buttons(), main);
        // Android keeps it for the time without this service.
        ComponentName button = new ComponentName(this, MediaButton.class);
        if (Build.VERSION.SDK_INT >= 31) {
            session.setMediaButtonBroadcastReceiver(button);
        } else {
            Intent pressed = new Intent(Intent.ACTION_MEDIA_BUTTON).setComponent(button);
            session.setMediaButtonReceiver(PendingIntent.getBroadcast(this, 0, pressed, 0));
        }
        session.setActive(true);
        IntentFilter noisy = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(unplugged, noisy, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(unplugged, noisy);
        }
        created(this);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        show();
        if (intent != null && RESUME.equals(intent.getAction())) {
            Network.watch(getApplicationContext());
            resume(getApplicationContext(), getFilesDir().getPath());
        }
        // Without the app there is nothing to play.
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent intent) {
        if (!playing) {
            stopSelf();
        }
    }

    @Override
    public void onDestroy() {
        destroyed();
        main.removeCallbacksAndMessages(null);
        unregisterReceiver(unplugged);
        audio.abandonAudioFocusRequest(focus);
        awake.release();
        session.release();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    /** From Rust, on any thread. Without a title there is nothing to play any more. */
    void update(String title, String artist, String album, String coverPath, long length, long position,
            boolean playing) {
        main.post(() -> {
            if (title.isEmpty()) {
                stopSelf();
                return;
            }
            if (!coverPath.equals(this.coverPath)) {
                this.coverPath = coverPath;
                cover = coverPath.isEmpty() ? null : BitmapFactory.decodeFile(coverPath);
            }
            MediaMetadata.Builder track = new MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                    .putString(MediaMetadata.METADATA_KEY_ALBUM, album)
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, length);
            if (cover != null) {
                track.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, cover);
            }
            session.setMetadata(track.build());
            session.setPlaybackState(new PlaybackState.Builder()
                    .setActions(PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE
                            | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_SKIP_TO_NEXT
                            | PlaybackState.ACTION_SKIP_TO_PREVIOUS | PlaybackState.ACTION_SEEK_TO
                            | PlaybackState.ACTION_STOP)
                    .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED, position,
                            playing ? 1 : 0)
                    .build());
            setPlaying(playing);
            show();
        });
    }

    private void setPlaying(boolean now) {
        if (now == playing) {
            return;
        }
        playing = now;
        main.removeCallbacks(giveUp);
        if (now) {
            interrupted = false;
            awake.acquire();
            if (!focused) {
                focused = audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
                if (!focused) {
                    // Such as during a call.
                    pause();
                }
            }
        } else {
            awake.release();
            main.postDelayed(giveUp, PATIENCE_MS);
        }
    }

    /** Android itself makes the music quieter during short sounds. */
    private void focusChanged(int change) {
        Log.i("kokum", "audio focus: " + change);
        switch (change) {
            case AudioManager.AUDIOFOCUS_GAIN:
                focused = true;
                if (interrupted) {
                    play();
                }
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT:
                interrupted = playing;
                pause();
                break;
            case AudioManager.AUDIOFOCUS_LOSS:
                focused = false;
                interrupted = false;
                pause();
                break;
            default:
                break;
        }
    }

    private void show() {
        PendingIntent open = PendingIntent.getActivity(this, 0,
                getPackageManager().getLaunchIntentForPackage(getPackageName()), PendingIntent.FLAG_IMMUTABLE);
        Notification notification = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.note)
                .setContentIntent(open)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setStyle(new Notification.MediaStyle().setMediaSession(session.getSessionToken()))
                .build();
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(NOTIFICATION, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        } else {
            startForeground(NOTIFICATION, notification);
        }
    }

    /** From the lock screen, headphones, a watch or a car. */
    private static final class Buttons extends MediaSession.Callback {
        @Override
        public void onPlay() {
            play();
        }

        @Override
        public void onPause() {
            pause();
        }

        @Override
        public void onStop() {
            pause();
        }

        @Override
        public void onSkipToNext() {
            next();
        }

        @Override
        public void onSkipToPrevious() {
            previous();
        }

        @Override
        public void onSeekTo(long ms) {
            seek(ms);
        }
    }
}
