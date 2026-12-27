class AstCodemap < Formula
  desc "Local AST import graph, blast radius, tests, CODEOWNERS & git history for AI"
  homepage "https://jmclaughlin724.github.io/ast-codemap"
  if Hardware::CPU.arm?
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.6.1/codemap-aarch64-apple-darwin.tar.gz"
    sha256 "b3ca04706b7192a7dfffe403b4da0b5fa391d58bec21f0fd2950a0c07e808999"
  else
    url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.6.1/codemap-x86_64-apple-darwin.tar.gz"
    sha256 "5f5b3b48e18c39e5810a8b13bea1cb6b294fa7bca6a2bfe5bd1f801de4faf90b"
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
