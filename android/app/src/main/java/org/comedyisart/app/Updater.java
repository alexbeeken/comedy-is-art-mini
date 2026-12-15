package org.comedyisart.app;

import android.app.PendingIntent;
import android.app.job.JobInfo;
import android.app.job.JobScheduler;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageInstaller;
import android.os.Build;
import android.webkit.CookieManager;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;

/**
 * In-app updates. The server keeps the newest package and a small description of it
 * under {@link #URL} and gives them only to the signed-in owner, so every request here
 * carries the WebView's session cookie. Without a session there are no updates:
 * {@link SignedOut}.
 *
 * <p>Android only installs a package over this app if it is signed with the same key,
 * so a tampered download is refused by the system, not by this code.
 *
 * <p>Every method here blocks: call them off the main thread.
 */
final class Updater {
    /** The package's file name on the server, next to {@code version.json}. */
    private static final String APK = "comedy.apk";

    /** Where the server keeps them. Not a secret: it answers only a signed-in owner. */
    private static final String URL = MainActivity.SERVER + "/update";

    /** The server's session cookie, as named by the server (SESSION_COOKIE in src/core/auth.rs). */
    private static final String SESSION = "cia_session=";

    /** There is no signed-in session, or the server no longer accepts it. */
    static final class SignedOut extends Exception {
        SignedOut() {
            super("Not signed in.");
        }
    }

    /** What the server says the newest build is. */
    static final class Info {
        final int code;
        final String name;
        final String sha256;

        Info(int code, String name, String sha256) {
            this.code = code;
            this.name = name;
            this.sha256 = sha256;
        }
    }

    /** Told what Android made of an install; set by the screen that started it. */
    interface Listener {
        void onInstallResult(String message);
    }

    static volatile Listener listener;

    private Updater() {}

    // ------------------------------------------------------------- automatic updates

    private static final int JOB = 1;
    private static final long EVERY = 6 * 60 * 60 * 1000L;

    /** How many of the app's screens are showing; background installs wait for none. */
    private static final java.util.concurrent.atomic.AtomicInteger shown =
            new java.util.concurrent.atomic.AtomicInteger();

    /** Called with +1 from each screen's onStart and -1 from its onStop. */
    static void shown(int change) {
        shown.addAndGet(change);
    }

    static boolean onScreen() {
        return shown.get() > 0;
    }

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getSharedPreferences("updates", Context.MODE_PRIVATE);
    }

    /** Whether to fetch and install new versions in the background. Off until the owner turns it on. */
    static boolean auto(Context ctx) {
        return prefs(ctx).getBoolean("auto_update", false);
    }

    static void setAuto(Context ctx, boolean on) {
        prefs(ctx).edit().putBoolean("auto_update", on).apply();
        schedule(ctx);
    }

    /**
     * Makes Android's schedule match the setting: a check about every six hours, when
     * there is a network, while automatic updates are on; none otherwise. Safe to call
     * often: a check already scheduled is left alone, so its clock is not restarted.
     */
    static void schedule(Context ctx) {
        JobScheduler jobs = ctx.getSystemService(JobScheduler.class);
        if (jobs == null) {
            return;
        }
        if (!auto(ctx)) {
            jobs.cancel(JOB);
        } else if (jobs.getPendingJob(JOB) == null) {
            jobs.schedule(new JobInfo.Builder(JOB, new ComponentName(ctx, UpdateJob.class))
                    .setPeriodic(EVERY)
                    .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                    .setPersisted(true)
                    .build());
        }
    }

    /**
     * The background half of automatic updates, run by {@link UpdateJob}. Installs only
     * while the app is off screen, so it never closes under the owner's hands, and tries
     * each published version once, so one that Android refuses is not downloaded again
     * every six hours. The update screen's button is not bound by that.
     */
    static void inBackground(Context ctx) {
        if (!auto(ctx) || onScreen()) {
            return;
        }
        try {
            Info info = check();
            if (info.code <= BuildConfig.VERSION_CODE
                    || info.code == prefs(ctx).getInt("update_tried", 0)) {
                return;
            }
            File apk = download(ctx, info);
            if (onScreen()) {
                apk.delete();
                return;
            }
            prefs(ctx).edit().putInt("update_tried", info.code).apply();
            install(ctx, apk);
        } catch (Exception ignored) {
            // Not signed in, no network, nothing published, or a broken download: the next
            // check tries again.
        }
    }

    // ------------------------------------------------------------- fetch and install

    /**
     * Asks the server for one of the two files as the signed-in owner. The session
     * cookie is the WebView's; it is sent only to the server it belongs to.
     */
    private static HttpURLConnection get(String file) throws IOException, SignedOut {
        String address = URL + "/" + file;
        String cookies = CookieManager.getInstance().getCookie(address);
        if (cookies == null || !cookies.contains(SESSION)) {
            throw new SignedOut();
        }
        HttpURLConnection c = (HttpURLConnection) new URL(address).openConnection();
        c.setConnectTimeout(15000);
        c.setReadTimeout(30000);
        c.setUseCaches(false);
        // A redirect would carry the cookie along; the files are served directly.
        c.setInstanceFollowRedirects(false);
        c.setRequestProperty("Cookie", cookies);
        int status = c.getResponseCode();
        if (status == 401 || status == 403) {
            c.disconnect();
            throw new SignedOut();
        }
        return c;
    }

    static Info check() throws Exception {
        HttpURLConnection c = get("version.json");
        try {
            if (c.getResponseCode() != 200) {
                throw new IllegalStateException(
                        "No update is published on the server (" + c.getResponseCode() + ").");
            }
            ByteArrayOutputStream text = new ByteArrayOutputStream();
            try (InputStream in = c.getInputStream()) {
                copy(in, text, null, MAX_INFO);
            }
            JSONObject o = new JSONObject(new String(text.toByteArray(), StandardCharsets.UTF_8));
            return new Info(o.getInt("code"), o.getString("name"), o.getString("sha256"));
        } finally {
            c.disconnect();
        }
    }

    static File download(Context ctx, Info info) throws Exception {
        File out = new File(ctx.getCacheDir(), "update.apk");
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        HttpURLConnection c = get(APK);
        try {
            if (c.getResponseCode() != 200) {
                throw new IOException("The download failed (" + c.getResponseCode() + ").");
            }
            try (InputStream in = c.getInputStream();
                    OutputStream dst = new FileOutputStream(out)) {
                copy(in, dst, digest, MAX_APK);
            } catch (IOException e) {
                out.delete();
                throw e;
            }
        } finally {
            c.disconnect();
        }
        StringBuilder hex = new StringBuilder();
        for (byte b : digest.digest()) {
            hex.append(String.format("%02x", b));
        }
        if (!hex.toString().equalsIgnoreCase(info.sha256)) {
            out.delete();
            throw new IllegalStateException("The update did not download intact. Try again.");
        }
        return out;
    }

    /** Hands the package to Android, which asks the user to confirm when it has to. */
    static void install(Context ctx, File apk) throws IOException {
        PackageInstaller installer = ctx.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params =
                new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(ctx.getPackageName());
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED);
        }
        int id = installer.createSession(params);
        try (PackageInstaller.Session session = installer.openSession(id)) {
            try (OutputStream dst = session.openWrite(APK, 0, apk.length());
                    InputStream src = new FileInputStream(apk)) {
                copy(src, dst, null, MAX_APK);
                session.fsync(dst);
            }
            int flags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                flags |= PendingIntent.FLAG_MUTABLE;
            }
            PendingIntent result = PendingIntent.getBroadcast(
                    ctx, id, new Intent(ctx, UpdateReceiver.class), flags);
            session.commit(result.getIntentSender());
        }
        apk.delete();
    }

    /** The most that is read: the app is a few megabytes, its description a line. */
    private static final long MAX_APK = 64L * 1024 * 1024;
    private static final long MAX_INFO = 64L * 1024;

    /** Copies at most {@code max} bytes; more than that is an error, not a full disk. */
    private static void copy(InputStream in, OutputStream out, MessageDigest digest, long max)
            throws IOException {
        byte[] buf = new byte[64 * 1024];
        long total = 0;
        for (int n; (n = in.read(buf)) >= 0; ) {
            total += n;
            if (total > max) {
                throw new IOException("The download is larger than an update can be.");
            }
            if (digest != null) {
                digest.update(buf, 0, n);
            }
            out.write(buf, 0, n);
        }
    }
}
