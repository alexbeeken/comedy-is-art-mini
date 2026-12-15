# The Android app

The app in [`android/`](../android) is a small shell around your own Comedy is Art server. It opens the server full screen, keeps you on it, and signs in with **one passkey kept on the phone, then a PIN**. Everything you write stays on the Pi; the phone holds only the server's address and a session cookie.

You need:

- the server running on its public **https** address (passkeys do not work over plain http or a bare IP address);
- a phone with Android 9 or newer, a screen lock, and Google Play services;
- to build it: a JDK (17 or newer) and the Android SDK.

## 1. Build and install

```sh
cd android
./gradlew assembleDebug
adb install app/build/outputs/apk/debug/app-debug.apk
```

That is the quick way, signed with the debug key of the computer that built it.

For a build signed with your own key (https only), create a keystore and describe it in `android/keystore.properties`:

```sh
keytool -genkeypair -v -keystore comedy.keystore -alias comedy -keyalg RSA -keysize 4096 -validity 10000
```

```properties
storeFile=comedy.keystore
storePassword=…
keyAlias=comedy
keyPassword=…
```

```sh
./gradlew assembleRelease
adb install app/build/outputs/apk/release/app-release.apk
```

Keep `comedy.keystore` safe (both files are ignored by git). An update must be signed with the same key, or the phone refuses it.

## 2. Tell the server which app is yours

Android lets an app use a site's passkeys only when the site names the app's signing certificate. Print the certificate's fingerprint:

```sh
./gradlew signingReport        # the SHA-256 line of the variant you installed
```

Add it to `/etc/comedy/env` on the Pi and restart:

```sh
#   COMEDY_ANDROID_CERT=AA:BB:CC:…          (32 pairs; several builds: separate with commas)
systemctl restart comedy
curl https://your.domain/.well-known/assetlinks.json
```

The last command must print JSON with your fingerprint and the package `org.comedyisart.app`. Android reads this file from the **root of the domain**. If the app is served under a path (`https://example.org/writing`), also hand that one address to the app in nginx:

```nginx
location = /.well-known/assetlinks.json {
    proxy_pass http://127.0.0.1:8087/.well-known/assetlinks.json;
}
```

## 3. Set the phone up (once)

1. Open the app. It opens `https://tinysmall.duckdns.org/writing`; the address is fixed in `MainActivity.SERVER` and there is nothing to enter.
2. Sign in with your **backup password**, then your **PIN** (the phone has no passkey yet). The app takes you to Settings → Android app.
3. If Settings says there is no PIN yet (an install from before PINs), set one first.
4. **Create this phone's passkey.** There is only ever one phone passkey: creating a new one replaces it.

From then on the app's sign-in is: passkey (fingerprint, face or screen lock), then the PIN. The PIN is asked once a day: for 24 hours after you typed it on this phone, the passkey alone signs in, as long as it checked your fingerprint, face or screen lock. That is the same rule as in a browser.

Signing in is not needed every time the app opens. Once signed in, the phone stays signed in for 30 days, or until you sign out; opening the app in that time asks for nothing. "Use the backup password instead" on the sign-in page is the way in without the passkey; the PIN is asked after it.

## The PIN lock

- A wrong PIN ends the day without the PIN on every device, and locks the PIN for 1 hour. The next wrong one, once the hour is over, locks it for 2 hours, then 3, and so on. A right PIN resets the count.
- While it is locked the app cannot sign in. Nothing is checked during the lock, so trying again does not make it longer.
- Only someone who has passed the passkey can try a PIN, so nobody else can lock it.
- **Forgot the PIN?** The backup password does not get past it. On the Pi, run `comedy reset-code` (see [`INSTALL.md`](INSTALL.md)), sign in with the recovery code it prints, choose a password, then open Settings → PIN and save a new one. A PIN that is only locked opens again when the time is up.
- **Lost the phone?** In Settings, remove the passkey marked "Android app" and press "Sign out everywhere".

Password sign-in has the same hour-per-failure lock; see [`INSTALL.md`](INSTALL.md#signing-in-and-the-lock-after-a-wrong-password).

## Updating the app

The app updates itself from your own server, so a new build never needs a cable. The server gives the package only to the **signed-in owner**: sign in to the app first.

- **On the phone**: when a newer build is published, a bar at the bottom of the app says so. **Update** opens the app's update screen, which shows the installed version and an **Update this app** button. The same screen is always in the app icon's long-press menu, and on the "Can't reach your server" screen. If you are not signed in it says so, and nothing is downloaded. The first time, Android asks you to allow this app to install apps.
- **Publishing a build** (from the home network): `android/publish.sh`. It builds the release with a version number taken from the clock, and copies `comedy.apk` and `version.json` to `/var/www/comedy-update/` on the Pi.
- **Automatically**: tick **Update automatically** on the update screen (it is off until you do). The first time, Android opens its "Install unknown apps" switch for this app; allow it. From then on Android runs a check about every six hours when there is a network, and a newer build is installed while the app is not on screen, so it never closes under your hands. Each build is tried once this way; one that fails still installs from the button. It needs the app to be signed in, like every update. Android installs without asking only once the app has installed an update of itself before, so the first update after a cable install still needs the button and a confirmation. If Android asks for a confirmation while the app is closed, the app shows an "update ready" notification, but only if you have allowed its notifications in Android's settings (it never asks); otherwise the bar appears the next time you open it.

The two files are served by nginx at `/writing/update/`, and nginx first asks the app whether the request's session cookie is the owner's (`auth_request`). Nothing is served without one: no cookie, a guest's code, or a session that still owes its PIN all get a 401 or 403. Set it up once on the Pi: `sudo mkdir -p /var/www/comedy-update`, and next to the app's other nginx locations:

```nginx
location ^~ /writing/update/ {
    auth_request /writing/_update_auth;
    alias /var/www/comedy-update/;
    default_type application/octet-stream;
    add_header Cache-Control "private, no-store" always;
}
# 2xx only for the signed-in owner (401 nobody, 403 a guest). The reply's body is not used.
location = /writing/_update_auth {
    internal;
    proxy_pass http://127.0.0.1:8087/api/improv/deck;
    proxy_method GET;
    proxy_pass_request_body off;
    proxy_set_header Content-Length "";
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header Forwarded "";
}
```

The app sends the WebView's session cookie with its update requests, and only to your server. Android installs an update only if it is signed with the same key as the installed app, and the app checks the download against the SHA-256 in `version.json`.

## What the app does not do

- **Google Calendar connection**: Google's sign-in opens in the phone's browser, not in the app. Connect it once from a computer.
- **Printing a script**: use a browser.
- Links to other sites open in the browser.

## If the passkey step fails

- `curl https://your.domain/.well-known/assetlinks.json` must show the fingerprint of the build that is installed. A debug build and a release build have different fingerprints; list both if you use both.
- Android caches that file. After changing it, wait a few minutes or reinstall the app.
- The phone needs a screen lock and an up-to-date "Android System WebView".
- `MainActivity.SERVER` must be the same host as `COMEDY_PUBLIC_URL`.
