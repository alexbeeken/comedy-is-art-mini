# Installing on a Raspberry Pi

This guide is for a Raspberry Pi Zero 2 W running DietPi (64-bit) that you can reach over SSH. Run everything as root (`sudo -i`) unless a step says otherwise. It assumes a hostname or IP for the Pi; below it is `pi.local`.

Use the `aarch64` download on a 64-bit system. Use `armv7-unknown-linux-gnueabihf` only on a 32-bit one (`uname -m` says `armv7l`).

## 1. Download and verify

Pick the release you want from the project's GitHub Releases page, then:

```sh
cd /tmp
VER=v0.1.0            # the release tag
T=aarch64-unknown-linux-gnu
BASE=https://github.com/alexbeeken/comedy-is-art-mini/releases/download/$VER
curl -fLO $BASE/comedy-$T.tar.gz
curl -fLO $BASE/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS     # must print "comedy-...: OK"
tar xzf comedy-$T.tar.gz
cd comedy-$T
```

If the check does not say `OK`, stop and download again.

## 2. Create the user and directories

```sh
install -m 0755 comedy /usr/local/bin/comedy
useradd --system --home-dir /var/lib/comedy --shell /usr/sbin/nologin comedy
install -d -o comedy -g comedy -m 0700 /var/lib/comedy
install -d -o comedy -g comedy -m 0700 /var/backups/comedy
install -d -m 0755 /etc/comedy
install -m 0640 -g comedy env.example /etc/comedy/env
```

## 3. Install the service

For now leave `COMEDY_PUBLIC_URL` pointing at the Pi on your home network, for example:

```sh
nano /etc/comedy/env
#   COMEDY_BIND=0.0.0.0:8087
#   COMEDY_PUBLIC_URL=http://pi.local:8087
```

Binding to `0.0.0.0` is only for this first setup on your home network. You will put it back in step 6.

```sh
install -m 0644 comedy.service /etc/systemd/system/comedy.service
systemctl daemon-reload
systemctl enable --now comedy
systemctl status comedy
```

## 4. Read the setup code and finish setup at home

On first start the app prints a one-time setup code. It is valid for 15 minutes; restarting the service makes a new one.

```sh
journalctl -u comedy | grep 'Setup code'
```

From a computer on the same network, open `http://pi.local:8087`. You are sent to the setup page. Enter the code and choose a **PIN** (4 to 8 digits) and a **backup password** (at least 12 characters). Signing in is a passkey and then the PIN; the password is for when no passkey is at hand, and is followed by the PIN too. Keep it in a password manager. You can add a passkey right after, and that is the quicker and safer way in from then on.

Do this before the site is reachable from the internet. Anyone who reaches the setup page first with the code owns the site, and only you can read the code.

Passkeys only work on the final HTTPS address, so add them after step 6, from Settings.

## 5. Install Caddy and point a domain at it

Install Caddy (`apt install caddy` on DietPi, or follow the Caddy docs). Create a DNS record for your domain pointing at your home's public IP, and forward ports 80 and 443 on your router to the Pi. Then:

```sh
cp Caddyfile.example /etc/caddy/Caddyfile
nano /etc/caddy/Caddyfile        # put your domain in place of comedy.example.com
systemctl reload caddy
```

Caddy gets a certificate on its own the first time someone visits.

## 6. Switch the app to the public address

```sh
nano /etc/comedy/env
#   COMEDY_BIND=127.0.0.1:8087
#   COMEDY_PUBLIC_URL=https://your.domain
systemctl restart comedy
```

Now only Caddy can reach the app. Open `https://your.domain`, sign in with the backup password, and add a passkey from Settings (from then on: passkey, then PIN). Do not skip the `COMEDY_PUBLIC_URL` change: it makes cookies `Secure` and sets the passkey domain.

## Alternative: under a path on a host you already serve

If you already run nginx for a domain with other apps on it, the app can live under a
path such as `https://example.org/writing/` instead of having its own domain. Skip
Caddy (step 5). Then:

1. Add the two `location` blocks from `nginx-subpath.example` to the existing
   `server { ... }` block for `example.org` (the one with the TLS certificate), with
   your path in place of `/writing`. nginx strips the path before passing requests on
   and forwards `Host`, `X-Forwarded-For` and `X-Forwarded-Proto`.

   The proxy must **overwrite** `X-Forwarded-For` with the real client address and
   clear `Forwarded`:

   ```nginx
   proxy_set_header X-Forwarded-For $remote_addr;
   proxy_set_header Forwarded "";
   ```

   Do not use `$proxy_add_x_forwarded_for`, which appends to whatever the visitor sent.
   The app rate-limits sign-in per client using the last `X-Forwarded-For` entry. If
   the header is missing, every visitor shares one bucket; the app then logs
   `warning: a sign-in request came from the local proxy without a usable
   X-Forwarded-For header` once, and stops refusing correct codes and passkeys in that
   bucket so nobody can lock you out, but per-client limits are gone until you fix the
   proxy. (Caddy sets the header correctly on its own.)

   The example also has, commented out, the other recommended settings: a `limit_req`
   rate limit on the sign-in, setup and passkey sign-in endpoints, `client_max_body_size
   2m`, HSTS and `Cross-Origin-Opener-Policy` headers for the server, and an
   `allow`/`deny` block that keeps `/writing/setup` reachable from your home network
   only. Do not set a `Content-Security-Policy` in nginx for this path: the app sends
   its own, scoped to `/writing/`, and an nginx one would replace or widen it.

   ```sh
   nano /etc/nginx/sites-enabled/example.org   # paste the blocks inside server { }
   nginx -t && systemctl reload nginx
   ```

2. Give the app the full public URL, path included, without a trailing slash:

   ```sh
   nano /etc/comedy/env
   #   COMEDY_BIND=127.0.0.1:8087
   #   COMEDY_PUBLIC_URL=https://example.org/writing
   systemctl restart comedy
   ```

   The app reads the path from `COMEDY_PUBLIC_URL` and puts it in front of every link,
   redirect and stylesheet URL it sends, and scopes its cookies to `Path=/writing/` so
   the other apps on the host never see them. The path may only use letters, digits,
   `.`, `_` and `-` per segment; anything else stops the app at startup with an error.
   On first start the setup code line in the journal ends with the full setup address
   (`.../writing/setup`).

3. Open `https://example.org/writing/` and sign in. Passkeys belong to the host
   (`example.org`), so another app on the same host that also uses passkeys shares
   that domain with this one; that is fine, each app only accepts its own.

Keep the `location` path and the path in `COMEDY_PUBLIC_URL` the same. If they differ,
pages load without styles and links go to the wrong place.

## Updating

```sh
# download and verify the new release as in step 1, then:
install -m 0755 comedy /usr/local/bin/comedy
systemctl restart comedy
```

Take a backup first (below). If the new version misbehaves, put the old binary back and restart. Updating the unit files is the same: copy them over, then `systemctl daemon-reload`.

### Updating on its own

Every push to `main` publishes a build to the rolling `main-latest` release. `comedy-update` installs it when it changes:

```sh
install -m 0755 comedy-update /usr/local/sbin/comedy-update
install -m 0644 comedy-update.service comedy-update.timer comedy-snapshot.service /etc/systemd/system/
install -m 0644 update.pub /etc/comedy/update.pub     # see "Signed updates"
systemctl daemon-reload
systemctl enable --now comedy-update.timer
```

**Signed updates.** `comedy-update` installs a build only if the release's `SHA256SUMS.sig` is a signature of its `SHA256SUMS` by the key in `/etc/comedy/update.pub`. Without that file it installs nothing. The key pair is made once, away from the Pi:

```sh
openssl genpkey -algorithm ed25519 -out comedy-release.pem    # private: a GitHub secret, and a copy somewhere safe
openssl pkey -in comedy-release.pem -pubout -out update.pub   # public: goes to /etc/comedy/update.pub on the Pi
```

The private key is the `RELEASE_SIGNING_KEY` secret of the repository's `release` environment (Settings → Environments), which only the release job of `.github/workflows/release.yml` can read. Copy `update.pub` to the Pi by hand; never fetch it from the release it is meant to check. With this, someone who can publish a release, or push to `main` without passing that environment's rules, still cannot run code on the Pi.

The timer runs the check every 15 minutes. A check is one small download (`SHA256SUMS`) and does nothing else when the build is already installed. For a new build it checks the signature, downloads the archive, checks it against `SHA256SUMS`, saves the database to `/var/backups/comedy/pre-update-*.db` (newest 5 kept), swaps the binary, restarts the service and waits up to a minute for `/healthz`. If the app does not answer, it puts the old binary and that database snapshot back, keeps what the failed build left in `/var/backups/comedy/failed-*`, marks the unit failed and does not try that build again.

```sh
journalctl -u comedy-update          # what it did
systemctl start comedy-update        # check now
systemctl disable --now comedy-update.timer   # stop updating on its own
```

It replaces only the binary. New unit files or nginx settings are still yours to copy over. To follow something other than `main-latest`, put `COMEDY_UPDATE_CHANNEL=<release tag>` in `/etc/comedy/update.env`. Anything merged to `main` runs on the Pi within about half an hour, so only use this where you trust everything that lands there.

## Backup and restore

One-off backup, safe while the app runs:

```sh
sudo -u comedy env COMEDY_DATA_DIR=/var/lib/comedy comedy backup /var/backups/comedy/now.db
```

### Daily verified backups

`comedy-backup` keeps one snapshot per day for the last 5 days and checks every one of them. It needs the `sqlite3` command.

```sh
apt install sqlite3
install -m 0755 comedy-backup /usr/local/sbin/comedy-backup
install -m 0644 comedy-backup.service comedy-backup.timer comedy-snapshot.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now comedy-backup.timer
systemctl start comedy-backup        # first backup now
journalctl -u comedy-backup -n 5
```

Each night at about 03:30 it:

1. checks the snapshots it already has (checksum and SQLite integrity) and renames any that fail to `<name>.corrupt`;
2. takes a new snapshot while the app runs;
3. checks the new one: SQLite integrity, the tables are there, and it has not lost more than half of its rows since the last good one. One that fails is kept as `rejected-<date>.db` and nothing else changes;
4. files it in `/var/backups/comedy/daily` as `comedy-<date>.db` with its checksum, next to a copy of `secret.key`;
5. only then deletes snapshots older than the newest 5.

Because old snapshots go only after a new one has passed, a bad day cannot push out the good ones. When a run finds a problem the unit ends failed, and the app shows a "Backups need attention" line at the top of Home until it is sorted out. It shows the same line if no backup has passed for two days. Files that were set aside keep the warning up until you delete them.

These files are on the same SD card as the app. To keep a second copy on another disk, name it in `/etc/comedy/backup.env`:

```sh
COMEDY_BACKUP_MIRROR=/mnt/usb/comedy-backups
COMEDY_BACKUP_MIRROR_MOUNT=/mnt/usb      # the run fails if this is not mounted
```

The mirror is checked and trimmed the same way. `COMEDY_BACKUP_KEEP=<n>` changes how many days are kept.

### Off-site copy (Backblaze B2)

`comedy-offsite` puts the daily snapshots in a private Backblaze B2 bucket every night at about 03:50, after the backup. Everything is encrypted on the Pi first (rclone crypt), and the bucket's key can add files but never delete them, so not even someone holding the Pi can remove the copies. It re-checks each snapshot's checksum before sending it, then downloads what it sent and compares. A run takes seconds.

If Vaultwarden is installed (`/mnt/dietpi_userdata/vaultwarden`), it also sends one copy of it, replaced each night: a consistent snapshot of its database, plus its keys and settings. The bucket keeps replaced copies for 7 days, then drops them.

```sh
apt install rclone
install -m 0755 comedy-offsite /usr/local/sbin/comedy-offsite
install -m 0644 comedy-offsite.service comedy-offsite.timer /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now comedy-offsite.timer
comedy-offsite setup        # asks for a Backblaze master key once; makes the bucket and its own key
```

`setup` uses the master key (Backblaze → Application Keys) once, to make the bucket and the add-only key, and does not keep it. It writes `/etc/comedy/offsite.env` (root, 0600), checks that uploading works and deleting does not, then sends the first copy. **Save the two passwords it prints** in a password manager: without them the copy cannot be read. `comedy-offsite secrets` prints them again, with how to restore elsewhere.

If an upload fails, the next night's backup shows it in the "Backups need attention" line on Home. It also shows the line when no upload has worked for 3 days. `journalctl -u comedy-offsite` has the details.

Restore:

```sh
systemctl stop comedy
rm -f /var/lib/comedy/comedy.db-wal /var/lib/comedy/comedy.db-shm
install -m 0600 -o comedy -g comedy /var/backups/comedy/daily/comedy-2026-12-01.db /var/lib/comedy/comedy.db
systemctl start comedy
```

On a new Pi, also put the saved `secret.key` back in `/var/lib/comedy` (mode 0600, owner `comedy`) before starting.

## Signing in, and the lock after a wrong password

- **Passkey, then PIN** (the normal way): your fingerprint, face or screen lock, then your PIN. The PIN is asked **once a day on each device**: for 24 hours after you typed it there, the same passkey signs in on that device with the fingerprint (or face, or screen lock) alone. A wrong PIN anywhere, a new PIN or password, signing out, or removing the passkey brings the PIN back at once. Add one passkey per computer in Settings. A wrong PIN locks the PIN for 1 hour, then an hour longer for each further wrong one; only someone who has passed a passkey can try a PIN.
- **Backup password**: for when no passkey is at hand. It takes the passkey's place, and the PIN follows it every time. A wrong password locks password sign-in for 1 hour; the next wrong one, once that hour is over, locks it for 2 hours, then 3, and so on. A right password resets the count. While it is locked, passkeys and guest codes keep working, so the lock cannot shut you out of a computer that has a passkey.
- The password field is open to anyone who can reach the site, so a stranger typing a wrong password also starts the lock. A browser you have already been signed in on is not affected by that: it keeps its own count, so your own devices can still use the password. Anywhere else, use your passkey and PIN, or see below.
- The Android app signs in the same way, with a passkey of its own. See [`ANDROID.md`](ANDROID.md).

## Lost your password, or locked out

On the Pi:

```sh
sudo -u comedy env COMEDY_DATA_DIR=/var/lib/comedy comedy reset-code
```

It removes the password, lifts the password and PIN locks, signs out every owner session and prints a one-time recovery code (`cia_…`). Paste that code into the sign-in page's password field: it takes you straight to choosing a new password, and stops working once you have. Passkeys and the PIN are kept.

A forgotten PIN is replaced the same way, since the backup password alone no longer gets past the PIN: run `comedy reset-code`, sign in with the recovery code, choose a password, then save a new PIN in Settings → PIN. A PIN that is only locked opens again when its time is up.

## Coming from a version with the long code

The first sign-in after updating, by passkey or by the old long code, asks you to choose a PIN and a backup password before anything else opens. After that the long code no longer works. Browsers that are already signed in stay signed in; Settings shows "No password yet" until you choose one.

## Uninstall

```sh
systemctl disable --now comedy comedy-backup.timer comedy-update.timer
rm -f /etc/systemd/system/comedy.service /etc/systemd/system/comedy-backup.service /etc/systemd/system/comedy-backup.timer \
  /etc/systemd/system/comedy-update.service /etc/systemd/system/comedy-update.timer \
  /etc/systemd/system/comedy-snapshot.service
systemctl daemon-reload
rm -f /usr/local/bin/comedy /usr/local/bin/comedy.prev /usr/local/sbin/comedy-update /usr/local/sbin/comedy-backup
rm -rf /var/lib/comedy-update /var/lib/comedy-stage
rm -r /etc/comedy
userdel comedy
```

Your notes are in `/var/lib/comedy` and `/var/backups/comedy`. Delete them too only if you are sure you do not want them. Remove the Caddy site block and reload Caddy to stop serving the domain.
