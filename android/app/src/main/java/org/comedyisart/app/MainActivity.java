package org.comedyisart.app;

import android.annotation.SuppressLint;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.net.Uri;
import android.net.http.SslError;
import android.os.Bundle;
import android.view.View;
import android.webkit.CookieManager;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.SslErrorHandler;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.TextView;

import androidx.activity.ComponentActivity;
import androidx.activity.OnBackPressedCallback;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.webkit.WebSettingsCompat;
import androidx.webkit.WebViewFeature;


/**
 * The whole app: a full-screen window onto the owner's Comedy is Art server, whose
 * address is fixed ({@link #SERVER}). It opens the server in a WebView that
 * <ul>
 *   <li>marks its requests with {@link #USER_AGENT_MARK}, which is how the server knows
 *       to offer the phone's own passkey (the PIN follows, as after every passkey),</li>
 *   <li>lets the site's pages use passkeys (the server's
 *       {@code /.well-known/assetlinks.json} must name this app's signing certificate),</li>
 *   <li>stays on the server: any other link opens in the browser.</li>
 * </ul>
 * Signing in, the PIN and its lock are all the server's doing; nothing secret is kept
 * here but the session cookie.
 */
public class MainActivity extends ComponentActivity {
    /** Added to the WebView's User-Agent. The server looks for {@code ComedyIsArtApp/}. */
    static final String USER_AGENT_MARK = " ComedyIsArtApp/1.0";

    /** The one server this app opens, without a trailing slash. Not configurable. */
    static final String SERVER = "https://tinysmall.duckdns.org/writing";

    private WebView web;
    private View offline;
    private TextView offlineDetail;

    private View updateBanner;
    private volatile long lastUpdateCheck;

    /** The page being loaded failed; cleared by Try again. */
    private boolean failed;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_main);
        web = findViewById(R.id.web);
        offline = findViewById(R.id.offline);
        offlineDetail = findViewById(R.id.offline_detail);

        keepClearOfSystemBars(findViewById(R.id.root));
        configureWebView();

        findViewById(R.id.retry).setOnClickListener(v -> retry());
        updateBanner = findViewById(R.id.update_banner);
        findViewById(R.id.offline_update).setOnClickListener(v -> openUpdate());
        findViewById(R.id.update_go).setOnClickListener(v -> openUpdate());
        findViewById(R.id.update_later).setOnClickListener(v -> updateBanner.setVisibility(View.GONE));
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                goBack(this);
            }
        });

        if (savedInstanceState == null || web.restoreState(savedInstanceState) == null) {
            open();
        } else {
            show(web);
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        web.saveState(outState);
    }

    @Override
    protected void onStart() {
        super.onStart();
        Updater.shown(1);
        Updater.schedule(this);
        lookForUpdate();
    }

    @Override
    protected void onStop() {
        Updater.shown(-1);
        super.onStop();
    }

    @Override
    protected void onPause() {
        super.onPause();
        // Write the session cookie to disk now, in case the app is killed in the background.
        CookieManager.getInstance().flush();
    }

    @Override
    protected void onDestroy() {
        web.destroy();
        super.onDestroy();
    }

    // ------------------------------------------------------------------ the WebView

    @SuppressLint("SetJavaScriptEnabled")
    private void configureWebView() {
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        settings.setUserAgentString(settings.getUserAgentString() + USER_AGENT_MARK);
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_AUTHENTICATION)) {
            WebSettingsCompat.setWebAuthenticationSupport(
                    settings, WebSettingsCompat.WEB_AUTHENTICATION_SUPPORT_FOR_APP);
        }
        CookieManager.getInstance().setAcceptCookie(true);
        web.setWebViewClient(new Client());
    }

    private final class Client extends WebViewClient {
        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            if (!request.isForMainFrame() || isOnServer(request.getUrl())) {
                return false;
            }
            // Only web links leave the app. A page (or a comment in one) must not be
            // able to start other apps through intent:, content:, file: or app schemes.
            String scheme = request.getUrl().getScheme();
            if (!"https".equalsIgnoreCase(scheme) && !"http".equalsIgnoreCase(scheme)) {
                return true;
            }
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, request.getUrl()));
            } catch (ActivityNotFoundException ignored) {
                // Nothing on the phone opens this link; stay where we are.
            }
            return true;
        }

        @Override
        public void onPageFinished(WebView view, String url) {
            if (!failed) {
                show(web);
            }
        }

        @Override
        public void onReceivedError(
                WebView view, WebResourceRequest request, WebResourceError error) {
            if (request.isForMainFrame()) {
                showOffline(String.valueOf(error.getDescription()));
            }
        }

        @Override
        public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
            // The page's process died (out of memory, or it crashed). This WebView is
            // finished; start the screen again with a fresh one instead of crashing.
            recreate();
            return true;
        }

        @Override
        public void onReceivedSslError(WebView view, SslErrorHandler handler, SslError error) {
            handler.cancel();
            showOffline(getString(R.string.error_certificate));
        }
    }

    /** True for addresses under the server's own address (scheme, host, port and base path). */
    private boolean isOnServer(Uri url) {
        Uri base = Uri.parse(SERVER);
        if (!same(base.getScheme(), url.getScheme())
                || !same(base.getAuthority(), url.getAuthority())) {
            return false;
        }
        String basePath = base.getPath() == null ? "" : base.getPath();
        String path = url.getPath() == null ? "" : url.getPath();
        return basePath.isEmpty() || path.equals(basePath) || path.startsWith(basePath + "/");
    }

    private static boolean same(String a, String b) {
        return a != null && a.equalsIgnoreCase(b);
    }

    private void open() {
        failed = false;
        show(web);
        web.loadUrl(SERVER + "/");
    }

    private void retry() {
        failed = false;
        if (web.getUrl() == null) {
            open();
        } else {
            web.reload();
        }
    }

    private void goBack(OnBackPressedCallback callback) {
        if (web.getVisibility() == View.VISIBLE && web.canGoBack()) {
            web.goBack();
        } else {
            callback.setEnabled(false);
            getOnBackPressedDispatcher().onBackPressed();
        }
    }

    // ------------------------------------------------------------------ updates

    /**
     * Asks the server, at most every ten minutes, whether a newer build is published,
     * and offers it in a bar at the bottom. Silent when there is none or it cannot tell,
     * which includes not being signed in: the server answers only the owner's session.
     */
    private void lookForUpdate() {
        long now = System.currentTimeMillis();
        if (now - lastUpdateCheck < 10 * 60 * 1000) {
            return;
        }
        lastUpdateCheck = now;
        new Thread(() -> {
            try {
                boolean newer = Updater.check().code > BuildConfig.VERSION_CODE;
                runOnUiThread(() -> {
                    if (!isDestroyed()) {
                        updateBanner.setVisibility(newer ? View.VISIBLE : View.GONE);
                    }
                });
            } catch (Exception ignored) {
                // Not signed in yet, no network or nothing published: look again the next
                // time the app comes to the front. The update screen says why when asked.
                lastUpdateCheck = 0;
            }
        }).start();
    }

    private void openUpdate() {
        updateBanner.setVisibility(View.GONE);
        startActivity(new Intent(this, UpdateActivity.class));
    }

    // ------------------------------------------------------------------ screens

    private void show(View screen) {
        for (View v : new View[] {web, offline}) {
            v.setVisibility(v == screen ? View.VISIBLE : View.GONE);
        }
    }

    private void showOffline(String detail) {
        failed = true;
        offlineDetail.setText(getString(R.string.offline_detail, SERVER, detail));
        show(offline);
    }

    // ------------------------------------------------------------------ window

    /**
     * Android draws apps under the status and navigation bars. Pad the content so
     * nothing sits beneath them, the camera cutout or the keyboard.
     */
    private static void keepClearOfSystemBars(View root) {
        ViewCompat.setOnApplyWindowInsetsListener(root, (v, insets) -> {
            Insets bars = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars()
                            | WindowInsetsCompat.Type.displayCutout()
                            | WindowInsetsCompat.Type.ime());
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return WindowInsetsCompat.CONSUMED;
        });
    }
}
