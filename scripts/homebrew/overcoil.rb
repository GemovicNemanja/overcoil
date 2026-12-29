cask "overcoil" do
  version "@VERSION@"
  sha256 "@SHA256@"

  url "https://github.com/GemovicNemanja/overcoil/releases/download/v#{version}/Overcoil-#{version}.zip"
  name "Overcoil"
  desc "Runs the commands your coding agents write, on demand or on a schedule"
  homepage "https://github.com/GemovicNemanja/overcoil"

  livecheck do
    url :url
    strategy :github_latest
  end

  auto_updates true
  depends_on arch: :arm64
  depends_on macos: :sequoia

  app "Overcoil.app"

  # The app's own step leaves both background items alone when another copy, in
  # ~/Applications, is the installed one, and only an app open from this copy is quit: a quit
  # by bundle identifier would quit the other copy too.
  uninstall early_script: {
              executable: "#{appdir}/Overcoil.app/Contents/MacOS/Overcoil",
              args:       ["--unregister-background"],
            },
            script:       {
              executable:   "/usr/bin/pkill",
              args:         ["-f", "^#{appdir}/Overcoil\\.app/Contents/MacOS/Overcoil( |$)"],
              must_succeed: false,
            }

  # The saved secrets and the signed policy chain go with the support folder: a keychain left
  # behind without it, or the folder without the keychain, starts the next install in lockdown.
  # While another copy stays in ~/Applications, its runtime uses them, so nothing goes.
  zap script: {
        executable: "/bin/sh",
        args:       [
          "-c",
          "if [ -e \"$HOME/Applications/Overcoil.app\" ]; then " \
          "echo \"Overcoil is still installed at $HOME/Applications/Overcoil.app, " \
          "which uses this data; uninstall it first\" >&2; " \
          "exit 1; fi; " \
          "for service in dev.overcoil.secret-slots dev.overcoil.policy-chain; do " \
          "while /usr/bin/security delete-generic-password -s \"$service\" >/dev/null 2>&1; do :; done; " \
          "done",
        ],
      },
      trash:  [
        "~/Library/Application Support/Overcoil",
        "~/Library/Caches/dev.overcoil.app",
        "~/Library/Caches/dev.overcoil.runtime",
        "~/Library/Caches/Overcoil",
        "~/Library/HTTPStorages/dev.overcoil.app",
        "~/Library/HTTPStorages/dev.overcoil.runtime",
        "~/Library/Logs/Overcoil",
        "~/Library/Preferences/dev.overcoil.app.plist",
        "~/Library/Preferences/dev.overcoil.runtime.plist",
        "~/Library/Saved Application State/dev.overcoil.app.savedState",
        "~/Library/Saved Application State/dev.overcoil.runtime.savedState",
      ]

  caveats <<~EOS
    Open Overcoil once after installing, reinstalling or upgrading it with Homebrew:
    opening it starts its background runtime and adds it to your login items.
  EOS
end
