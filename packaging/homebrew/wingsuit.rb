# Homebrew cask template, filled at release: the Release workflow sets `version`
# and `sha256` (the SHA-256 of Wingsuit-macOS.dmg as listed in SHA256SUMS) and
# attaches the filled wingsuit.rb to the release. The zero placeholder below
# never matches a real download, so an unfilled cask fails closed.
cask "wingsuit" do
  version "0.0.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/wingsuit-app/wingsuit/releases/download/v#{version}/Wingsuit-macOS.dmg",
      verified: "github.com/wingsuit-app/wingsuit/"
  name "Wingsuit"
  desc "Open-source voice and screen agent that clicks and types in your apps"
  homepage "https://wingsuit.run/"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: ">= :sonoma"

  app "Wingsuit.app"

  zap trash: [
    "~/.config/wingsuit",
    "~/.wingsuit",
    "~/Library/Application Support/Wingsuit",
    "~/Library/Logs/Wingsuit",
    "~/Library/Preferences/ai.wingsuit.app.plist",
  ]

  caveats <<~EOS
    Wingsuit is not notarized yet. The first time you open it, macOS blocks it:
    open System Settings > Privacy & Security and click Open Anyway.
  EOS
end
