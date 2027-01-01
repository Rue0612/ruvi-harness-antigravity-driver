#!/bin/sh
# Stand-in for `agy login` in tests, as agy 1.6.4 behaves: it keeps the login
# in $HOME/.gemini/antigravity-cli, uses the browser only with a display, asks
# for a plan at sign-in, and refreshes nothing on disk with `--status`.
dir="$HOME/.gemini/antigravity-cli"
file="$dir/antigravity-oauth-token-unified"
[ "$1" = "login" ] || exit 2
if [ "$2" = "--status" ]; then
  if [ -s "$file" ] && [ -f "$file-session" ]; then
    echo 'Signed in as fake@example.com (Google OAuth).'
    exit 0
  fi
  echo "Error: not signed in; run 'antigravity login' to sign in" >&2
  exit 1
fi
if [ "$2" = "--no-browser" ]; then
  echo 'Open this URL in a browser to sign in with Google:'
  echo
  echo '  https://accounts.google.com/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=s'
  echo
  echo 'Paste the authorization code (or full callback URL) and press Enter:'
  read -r code
  [ "$code" = 'good-code' ] || { echo "Error: invalid authorization code $code" >&2; exit 1; }
else
[ -n "$DISPLAY" ] || exit 9
echo 'Opening your browser to sign in with Google...'
echo "If the browser doesn't open automatically, visit:"
echo
echo '  https://accounts.google.com/o/oauth2/auth?redirect_uri=http%3A%2F%2Flocalhost%3A1%2Fauth%2Fcallback&state=s'
echo
echo 'Waiting for sign-in to complete...'
fi
plans=1
[ -f "$AGY_LOGIN_DIR/../plans" ] && plans=$(cat "$AGY_LOGIN_DIR/../plans")
printf 'Select a plan for fake@example.com:\n  1. g1-pro-tier\n'
printf 'Enter plan number (1-%s, or q to cancel): ' "$plans"
read -r choice
[ "$choice" = 1 ] || exit 1
echo 'fake-login' > "$file"
: > "$file-session"
: > "$dir/jetski_state.pbtxt"
mkdir -p "$dir/cache"
echo 'Signed in as fake@example.com (g1-pro-tier).'
