cask "antigravity-usage-monitor" do
  version "0.7.0"
  sha256 "fdab49ff5e51ea6918e5e3b3681faf3a84c6d48de914532a79a0cecb4d4da9c7"

  url "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v#{version}/AntigravityUsageMonitor-#{version}-macOS-arm64.zip"
  name "Antigravity Usage Monitor"
  desc "Native Swift 6 macOS menu bar monitor for Antigravity official quota and local token usage"
  homepage "https://github.com/gnmsss/antigravity-usage-monitor"

  depends_on macos: ">= :sequoia"
  depends_on arch: :arm64

  app "Antigravity Usage Monitor.app"

  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Antigravity Usage Monitor.app"],
                   must_succeed: false
  end

  zap trash: [
    "~/Library/Application Support/AntigravityUsageMonitor",
    "~/Library/Preferences/com.cassian.antigravity-usage-monitor.plist",
    "~/.gemini/config/plugins/antigravity-usage-monitor",
    "~/.gemini/antigravity/plugin_data/antigravity-usage-monitor",
    "~/.gemini/antigravity-cli/plugin_data/antigravity-usage-monitor",
  ]

  caveats <<~EOS
    This app is ad-hoc self-signed (not notarized by Apple).
    Homebrew automatically cleared the quarantine attribute during installation so you can open it directly.
  EOS
end
