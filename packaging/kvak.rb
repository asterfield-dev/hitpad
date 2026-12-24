# SPDX-License-Identifier: Apache-2.0
cask "kvak" do
  version "@VERSION@"
  sha256 "@DMG@"

  url "https://github.com/asterfield-dev/kvak/releases/download/v#{version}/kvak-#{version}.dmg"
  name "kvak"
  desc "Soundboard for calls, games and streams"
  homepage "https://github.com/asterfield-dev/kvak"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on :macos

  app "kvak.app"
  binary "#{appdir}/kvak.app/Contents/MacOS/kvak"

  uninstall quit: "dev.kvak.app"

  zap delete: "/Library/Audio/Plug-Ins/HAL/Kvak.driver",
      trash:  [
        "~/Library/Application Support/kvak",
        "~/Library/LaunchAgents/dev.kvak.app.plist",
      ]

  caveats <<~EOS
    The first page of kvak installs the virtual microphone. Uninstalling the cask leaves it:
    remove it before that in Settings, Devices.
  EOS
end
