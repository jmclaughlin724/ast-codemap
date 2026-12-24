class AstCodemap < Formula
  desc "Local AST import graph, blast radius, tests, CODEOWNERS & git history for AI"
  homepage "https://jmclaughlin724.github.io/ast-codemap"
  if Hardware::CPU.arm?
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.5.6/codemap-aarch64-apple-darwin.tar.gz"
    sha256 "85e4854d7e0c663689e022ccef5cc9e077e98bf62b6fc60a62de46ad87d45205"
  else
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.5.6/codemap-x86_64-apple-darwin.tar.gz"
    sha256 "e999462108904b1686425bb4e1c0d4c0d2f01f40c461fe0df446f02ebc125795"
  end
  license "MIT"

  depends_on :macos

  def install
    bin.install "codemap"
  end

  test do
    assert_match "codemap #{version}", shell_output("#{bin}/codemap --version")
  end
end
