# Only rollback_with_projects reads this installation. Keep the actual previous
# binary and session Pack. Thin installations have no web directory of their own.
rollback_fixture() {
  local install=$1 scratch=$2
  if [[ -d $install/share/matrix-next/page ]]; then
    export ROLLBACK_INSTALL=$install
    return
  fi
  export ROLLBACK_INSTALL=$scratch/rollback
  local share=$ROLLBACK_INSTALL/share/matrix-next
  mkdir -p "$share/page"
  ln -s "$install/bin" "$ROLLBACK_INSTALL/bin"
  cp -R "$install/share/matrix-next/session" "$share/session"
  printf '<html>rollback</html>\n' > "$share/page/index.html"
  printf '// rollback\n' > "$share/page/sw.js"
  printf "// app\n" > "$share/page/app.js"
  printf "body {}\n" > "$share/page/app.css"
  printf '{}\n' > "$share/page/manifest.webmanifest"
}
