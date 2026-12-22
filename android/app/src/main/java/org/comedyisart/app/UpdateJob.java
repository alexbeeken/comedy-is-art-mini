package org.comedyisart.app;

import android.app.job.JobParameters;
import android.app.job.JobService;

/**
 * "Update automatically": Android's JobScheduler runs this about every six hours when
 * there is a network (see {@link Updater#schedule}). It looks for a newer build and,
 * with the app off screen, installs it.
 */
public class UpdateJob extends JobService {
    @Override
    public boolean onStartJob(JobParameters params) {
        new Thread(() -> {
            Updater.inBackground(getApplicationContext());
            jobFinished(params, false);
        }).start();
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters params) {
        // Cut short by Android; the next period tries again.
        return false;
    }
}
