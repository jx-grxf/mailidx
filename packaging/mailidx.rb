class Mailidx < Formula
  desc "Fast Apple Mail MCP server that reads Mail's own index"
  homepage "https://github.com/jx-grxf/mailidx"
  url "https://github.com/jx-grxf/mailidx/releases/download/v@VERSION@/mailidx-macos-universal.tar.gz"
  version "@VERSION@"
  sha256 "@SHA256@"
  license "MIT"

  depends_on :macos

  def install
    bin.install "mailidx"
  end

  def caveats
    "Run `mailidx setup` to check permissions and add it to Claude, Codex or Cursor."
  end

  test do
    system bin/"mailidx", "config", "set", "send_locked", "true"
    assert_equal "true", shell_output("#{bin}/mailidx config get send_locked").strip
  end
end
