package org.comedyisart.app;

import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.provider.Settings;
import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.TextView;

import androidx.activity.ComponentActivity;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import java.io.File;

/**
 * "Update this app": shows the installed version and fetches the newest build from the
 * owner's server, which hands it only to the signed-in owner: the download carries the
 * WebView's session cookie, and the screen says to sign in first when there is none. Opened from the bar {@link MainActivity} shows when a
 * newer build exists, from its "can't reach your server" screen, and from the app
 * icon's long-press menu.
 */
public class UpdateActivity extends ComponentActivity implements Updater.Listener {
    private Button update;
    private TextView status;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_update);
        update = findViewById(R.id.update);
        status = findViewById(R.id.status);
        ((TextView) findViewById(R.id.version)).setText(getString(
                R.string.update_version,
                BuildConfig.VERSION_NAME + " (" + BuildConfig.VERSION_CODE + ")"));
        update.setOnClickListener(v -> run());
        findViewById(R.id.back).setOnClickListener(v -> finish());
        CheckBox auto = findViewById(R.id.auto);
        auto.setChecked(Updater.auto(this));
        auto.setOnCheckedChangeListener((box, on) -> chooseAuto(on));

        View root = findViewById(R.id.root);
        int pad = root.getPaddingLeft();
        ViewCompat.setOnApplyWindowInsetsListener(root, (v, insets) -> {
            Insets bars = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            v.setPadding(pad + bars.left, pad + bars.top, pad + bars.right, pad + bars.bottom);
            return WindowInsetsCompat.CONSUMED;
        });
    }

    @Override
    protected void onStart() {
        super.onStart();
        Updater.shown(1);
        Updater.listener = this;
    }

    @Override
    protected void onStop() {
        if (Updater.listener == this) {
            Updater.listener = null;
        }
        Updater.shown(-1);
        super.onStop();
    }

    /**
     * Ticking the box is the owner's consent to background installs. Android also needs
     * its own "install unknown apps" switch on for this app; open it if it is still off.
     */
    private void chooseAuto(boolean on) {
        Updater.setAuto(this, on);
        if (on && !getPackageManager().canRequestPackageInstalls()) {
            try {
                startActivity(new Intent(
                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:" + getPackageName())));
            } catch (Exception ignored) {
                // No such settings screen on this phone; the manual button still asks.
            }
        }
    }

    private void run() {
        update.setEnabled(false);
        say(getString(R.string.update_checking), false);
        new Thread(() -> {
            try {
                Updater.Info info = Updater.check();
                if (info.code <= BuildConfig.VERSION_CODE) {
                    say(getString(R.string.update_current), true);
                    return;
                }
                say(getString(R.string.update_downloading, info.name), false);
                File apk = Updater.download(this, info);
                say(getString(R.string.update_installing), false);
                Updater.install(this, apk);
            } catch (Updater.SignedOut e) {
                say(getString(R.string.update_sign_in), true);
            } catch (Exception e) {
                String why = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
                say(getString(R.string.update_failed, why), true);
            }
        }).start();
    }

    /** Android's answer; on success it usually restarts the app before this is seen. */
    @Override
    public void onInstallResult(String message) {
        say(message, true);
    }

    private void say(String message, boolean done) {
        runOnUiThread(() -> {
            status.setText(message);
            if (done) {
                update.setEnabled(true);
            }
        });
    }
}
