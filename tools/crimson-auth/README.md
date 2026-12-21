# Crimson on Android

The phone UI uses YMusic's Android player and library. Home opens video and Music starts in audio mode. Open a portrait shelf to use Shorts. Swipe vertically for one clip at a time or use the arrow buttons. Tap to pause.

## Build and install

Use the Crimson Android preview workflow on the fork. Until the workflow reaches the default branch, a change in androidApp, commonUi or engine-js pushed to crimson/mobile starts the build. Once merged, Run workflow is available too. The job builds pinned FFmpeg dependencies on Linux and uploads debug APKs for four ABIs.

For a OnePlus 10 Pro install the arm64-v8a APK from the Crimson-Android artifact. Debug builds install separately from the release. A fresh CI runner may use a different debug signing key. For updates that retain app data, use a stable private signing key locally.

## Set up browser sign-in

This uses Google's [web server flow](https://developers.google.com/identity/protocols/oauth2/web-server) with the [subscriptions](https://developers.google.com/youtube/v3/docs/subscriptions/list) and [playlists](https://developers.google.com/youtube/v3/docs/playlists/list) APIs. Without a configured server the account page explains what is missing and anonymous playback remains available.

1. Enable YouTube Data API v3 in Google Cloud. Set up OAuth consent in testing mode, add your account as a test user and select only the youtube.readonly scope.
2. Create a Web application OAuth client. Register the exact redirect URI `https://your-host.example/callback` with your domain substituted.
3. On a server you control, run `node --test tools/crimson-auth/test.mjs` with Node 22 or newer. Configure ORIGIN as the HTTPS origin without a path or trailing slash. Supply CLIENT_ID and CLIENT_SECRET from your server's secrets manager. Keep them out of the APK and repository.
4. Run one instance of `node tools/crimson-auth/server.mjs`. Route /start, /callback and /library through your HTTPS reverse proxy to loopback port 8080. Disable request, header and query logging and caching. Rate limit requests.
5. Set the fork's Actions variable CRIMSON_ORIGIN to the public HTTPS origin. Build again. For a local Linux build use the same environment variable when running Gradle.
6. Open Account and select Sign in. Approve access in your default browser. Confirm Open if prompted to return to Crimson. Keep the app running. Retry if you cancel, the app closes or the return expires.

The browser uses a short-lived same-site cookie for request validation. No YouTube cookies are imported. The redirect carries a single-use ticket. The original app must supply a separate random proof. The server exchanges the code and reads up to 1,000 subscriptions and 1,000 playlists. It returns IDs and titles, without storing refresh tokens. Sign-out or process exit clears the in-memory snapshot. Revoke the grant in Google Account to remove consent.

This is a read-only import. Public channels and playlists open in the existing player. Private playback, signed-in Home, likes and playlist editing still require a web session. Windows authentication is unchanged.
