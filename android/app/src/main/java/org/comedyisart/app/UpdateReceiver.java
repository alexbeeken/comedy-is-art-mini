package org.comedyisart.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.os.Build;

/**
 * Hears back from Android about an install started by {@link Updater#install}, and,
 * after a new build has been installed, puts the periodic check back.
 */
public class UpdateReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context ctx, Intent intent) {
        if (Intent.ACTION_MY_PACKAGE_REPLACED.equals(intent.getAction())) {
            Updater.schedule(ctx);
            return;
        }
        int status = intent.getIntExtra(
                PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION && !Updater.onScreen()) {
            // Android wants a confirmation this time, and nothing may open a screen from
            // the background: drop the install and ask the owner in.
            try {
                ctx.getPackageManager().getPackageInstaller().abandonSession(
                        intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1));
            } catch (Exception ignored) {
                // Already gone.
            }
            notifyReady(ctx);
            return;
        }
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                    ? intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent.class)
                    : legacyConfirm(intent);
            if (confirm != null) {
                ctx.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            }
            return;
        }
        String message;
        if (status == PackageInstaller.STATUS_SUCCESS) {
            message = ctx.getString(R.string.update_done);
        } else if (status == PackageInstaller.STATUS_FAILURE_ABORTED) {
            message = ctx.getString(R.string.update_cancelled);
        } else {
            String why = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);
            message = ctx.getString(R.string.update_refused, why == null ? "unknown reason" : why);
        }
        Updater.Listener listener = Updater.listener;
        if (listener != null) {
            listener.onInstallResult(message);
        }
    }

    /**
     * "Update ready, open the app to install". Says nothing when notifications are not
     * allowed (the app never asks for them): the bar inside the app still offers it.
     */
    private static void notifyReady(Context ctx) {
        NotificationManager nm = ctx.getSystemService(NotificationManager.class);
        if (nm == null || !nm.areNotificationsEnabled()) {
            return;
        }
        nm.createNotificationChannel(new NotificationChannel(
                "updates", ctx.getString(R.string.update_channel),
                NotificationManager.IMPORTANCE_DEFAULT));
        PendingIntent open = PendingIntent.getActivity(
                ctx, 1, new Intent(ctx, UpdateActivity.class),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        nm.notify(1, new Notification.Builder(ctx, "updates")
                .setSmallIcon(R.drawable.ic_update)
                .setContentTitle(ctx.getString(R.string.update_ready_title))
                .setContentText(ctx.getString(R.string.update_ready_text))
                .setAutoCancel(true)
                .setContentIntent(open)
                .build());
    }

    @SuppressWarnings("deprecation")
    private static Intent legacyConfirm(Intent intent) {
        return intent.getParcelableExtra(Intent.EXTRA_INTENT);
    }
}
