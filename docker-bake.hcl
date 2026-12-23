variable "VERSION" {
  default = "dev"
}

group "default" {
  targets = ["feedd"]
}

target "feedd" {
  target    = "feedd"
  platforms = ["linux/amd64", "linux/arm64"]
  tags = [
    "ghcr.io/henry40408/feedd:${VERSION}",
    "ghcr.io/henry40408/feedd:latest",
  ]
  labels = {
    "org.opencontainers.image.source" = "https://github.com/henry40408/forge"
  }
}
