# Security

IConnect can see and control a phone, so please report security problems privately: open the repository's **Security** tab
and choose **Report a vulnerability**. Please don't open a public issue for them.

Only the latest release gets fixes.

## What IConnect keeps on your computer

- **Wi-Fi pairing keys**, in `~/.local/share/iconnect/phones` on Linux and in the IConnect folder of your user's app data on
  Windows. Whoever has such a key can connect to the phone on the same network. On Linux only your user can read them.
  *Forget Wi-Fi phones* in the settings deletes them from the computer.
- **Settings**, with a name for this computer.

While you pair over Wi-Fi, and only then, IConnect announces the computer's name on the local network and listens on TCP port
27127. Pairing takes a new six-digit code each time, typed on the phone.

IConnect has no server, no account and no usage statistics.

## What it talks to

- Your iPhone, by USB or on the local network
- GitHub, to download the developer image that iOS needs for screen access
- Apple, to have that image signed for your phone. This sends the phone's chip identifiers.
