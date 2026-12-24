class AstCodemap < Formula
  desc "Local AST import graph, blast radius, tests, CODEOWNERS & git history for AI"
  homepage "https://jmclaughlin724.github.io/ast-codemap"
  if Hardware::CPU.arm?
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.5.7/codemap-aarch64-apple-darwin.tar.gz"
    sha256 "9d83836fd929d13e10654233ff5b67e5801ad95032e7920a188c5af76127e086"
  else
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.5.7/codemap-x86_64-apple-darwin.tar.gz"
    sha256 "0fa3863d1df0a9003888950af3c4c9b40ef35883693594b4f1a02277849b8f18"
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
