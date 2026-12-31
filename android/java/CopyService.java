package io.github.ninjakasav.kokum.trial;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;

/**
 * Lets Kokum make its offline copies without a screen. Android starts it once there is a network whose data
 * is free, also a while after Kokum was left, and again when that network was lost meanwhile. The copies are
 * made in Rust; see copies.rs.
 */
public final class CopyService extends JobService {
    private static final String CHANNEL = "copies";
    private static final int JOB = 1;
    /** PlaybackService has the first. */
    private static final int NOTIFICATION = 2;

    static {
        System.loadLibrary("kokum_android");
    }

    // All of this belongs to the main thread.
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static CopyService running;
    /** Empty until a track is being copied. */
    private static String title = "";
    private static int number;
    private static int total;

    private JobParameters job;

    /** Copies whatever is missing. There may be no screen, and the process may be new. */
    private static native void begin(Context app, String folder);

    private static native void stop();

    /** From Rust, on any thread: a track is being copied. */
    static void copying(Context app, String title, int number, int total) {
        MAIN.post(() -> {
            CopyService.title = title;
            CopyService.number = number;
            CopyService.total = total;
            MainActivity.askForNotifications();
            if (running == null) {
                schedule(app);
            } else {
                running.show();
            }
        });
    }

    /** From Rust, on any thread: nothing more can be copied now, and perhaps it works again later. */
    static void ended(Context app, boolean again) {
        MAIN.post(() -> {
            title = "";
            JobScheduler jobs = app.getSystemService(JobScheduler.class);
            if (running != null) {
                running.finish(again);
            } else if (!again) {
                jobs.cancel(JOB);
            } else if (jobs.getPendingJob(JOB) == null) {
                schedule(app);
            }
        });
    }

    private static void schedule(Context app) {
        JobScheduler jobs = app.getSystemService(JobScheduler.class);
        JobInfo.Builder job = new JobInfo.Builder(JOB, new ComponentName(app, CopyService.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED);
        if (Build.VERSION.SDK_INT >= 34) {
            // It may take as long as it needs, but only a visible app can ask for that.
            if (jobs.schedule(job.setUserInitiated(true).build()) == JobScheduler.RESULT_SUCCESS) {
                return;
            }
            job.setUserInitiated(false);
        }
        if (jobs.getPendingJob(JOB) == null) {
            jobs.schedule(job.build());
        }
    }

    @Override
    public boolean onStartJob(JobParameters parameters) {
        Log.i("kokum", "Android lets Kokum copy");
        job = parameters;
        running = this;
        getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel(CHANNEL, "Offline copies", NotificationManager.IMPORTANCE_LOW));
        show();
        Network.watch(getApplicationContext());
        begin(getApplicationContext(), getFilesDir().getPath());
        return true;
    }

    /** The network is gone, or Android needs the phone for something else. */
    @Override
    public boolean onStopJob(JobParameters parameters) {
        Log.i("kokum", "Android stops the copying: "
                + (Build.VERSION.SDK_INT >= 31 ? parameters.getStopReason() : "no reason"));
        leave();
        return true;
    }

    private void finish(boolean again) {
        jobFinished(job, again);
        leave();
    }

    private void leave() {
        running = null;
        if (Build.VERSION.SDK_INT < 34) {
            getSystemService(NotificationManager.class).cancel(NOTIFICATION);
        }
    }

    private void show() {
        PendingIntent open = PendingIntent.getActivity(this, 0,
                getPackageManager().getLaunchIntentForPackage(getPackageName()), PendingIntent.FLAG_IMMUTABLE);
        PendingIntent stop = PendingIntent.getBroadcast(this, 0, new Intent(this, Stop.class),
                PendingIntent.FLAG_IMMUTABLE);
        boolean known = !title.isEmpty();
        Notification notification = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.note)
                .setContentTitle(known ? "Copying " + number + " of " + total : "Copying music")
                .setContentText(title)
                .setProgress(total, number - 1, !known)
                .setContentIntent(open)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .addAction(new Notification.Action.Builder((Icon) null, "Stop", stop).build())
                .build();
        if (Build.VERSION.SDK_INT >= 34) {
            setNotification(job, NOTIFICATION, notification, JOB_END_NOTIFICATION_POLICY_REMOVE);
        } else {
            getSystemService(NotificationManager.class).notify(NOTIFICATION, notification);
        }
    }

    /** The notification's button. */
    public static final class Stop extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            stop();
            // At once, although a slow server may still hold up the last download.
            if (running != null) {
                running.finish(false);
            }
        }
    }
}
