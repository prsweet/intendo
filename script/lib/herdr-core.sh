# Shared helpers for bundling the pinned herdr-core release.
# Sourced by script/bundle-mac and script/bundle-linux.

HERDR_VERSION="0.1.23"
HERDR_RELEASES_URL="${HERDR_RELEASES_URL:-https://releases.herdr.dev}"
HERDR_MACOS_AARCH64_SHA256="42627cb9328d181b80aaa82f64e4f404fd7df12f9f8c723269d7208d5ea76d09"
HERDR_MACOS_X86_64_SHA256="e0fb56a1ed6209bfff082ad78344e2b5847fbe3122db55df355d5bbb4c2a8e33"
HERDR_LINUX_AARCH64_SHA256="7ea2d4a3ed1d5b8b93331f72666aabf6e219dc73c1791a84ab4ff4a6ef93483d"
HERDR_LINUX_X86_64_SHA256="c2779a183d8dae5183e08a3492b7fcb24e95d5da26386428365a884a9c02066d"
HERDR_MACOS_SIGNING_REQUIREMENT='=identifier "dev.herdr.core" and anchor apple generic and certificate leaf[subject.OU] = "2W9652Q7QR"'

herdr_release_spec() {
    local target_triple=$1
    case "$target_triple" in
        aarch64-apple-darwin)
            echo "macos-aarch64 ${HERDR_MACOS_AARCH64_SHA256}"
            ;;
        x86_64-apple-darwin)
            echo "macos-x86_64 ${HERDR_MACOS_X86_64_SHA256}"
            ;;
        aarch64-unknown-linux-gnu | aarch64-unknown-linux-musl)
            echo "linux-aarch64 ${HERDR_LINUX_AARCH64_SHA256}"
            ;;
        x86_64-unknown-linux-gnu | x86_64-unknown-linux-musl)
            echo "linux-x86_64 ${HERDR_LINUX_X86_64_SHA256}"
            ;;
        *)
            echo "Unsupported architecture for herdr-core: ${target_triple}" >&2
            return 1
            ;;
    esac
}

herdr_sha256() {
    local file=$1
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | cut -d ' ' -f 1
    else
        shasum --algorithm 256 "$file" | cut -d ' ' -f 1
    fi
}

herdr_fetch_and_extract() {
    local target_triple=$1
    local extract_dir=$2

    local spec
    spec=$(herdr_release_spec "$target_triple")
    local platform expected_sha256
    read -r platform expected_sha256 <<< "$spec"

    if ! command -v curl >/dev/null 2>&1; then
        echo "curl is not installed. Please install curl to continue." >&2
        return 1
    fi

    local base_url="${HERDR_RELEASES_URL%/}"
    local url="${base_url}/core/${HERDR_VERSION}/herdr-core-${platform}.tar.gz"
    local archive="${extract_dir}/herdr-core.tar.gz"

    curl --silent --show-error --fail --location --output "$archive" "$url"

    local actual_sha256
    actual_sha256=$(herdr_sha256 "$archive")
    if [[ "$actual_sha256" != "$expected_sha256" ]]; then
        echo "SHA-256 mismatch for ${url}: expected ${expected_sha256}, got ${actual_sha256}" >&2
        return 1
    fi

    tar -xzf "$archive" -C "$extract_dir"
    rm -f "$archive"
}

herdr_copy_notices() {
    local source_dir=$1
    local notices_dir=$2

    mkdir -p "$notices_dir"
    cp "${source_dir}/LICENSE" "${notices_dir}/LICENSE"
    cp "${source_dir}/THIRD-PARTY-NOTICES" "${notices_dir}/THIRD-PARTY-NOTICES"
    printf '%s\n' "$HERDR_VERSION" > "${notices_dir}/VERSION"
}

bundle_herdr_macos() {
    local target_triple=$1
    local app_path=$2

    (
        local temp_dir
        temp_dir=$(mktemp -d)
        trap 'rm -rf "$temp_dir"' EXIT

        herdr_fetch_and_extract "$target_triple" "$temp_dir"

        local source_app="${temp_dir}/Herdr Core.app"
        if [[ ! -x "${source_app}/Contents/MacOS/herdr-core" ]]; then
            echo "Downloaded herdr-core archive is missing Herdr Core.app" >&2
            exit 1
        fi

        if [[ "${HERDR_RELEASES_URL%/}" == "https://releases.herdr.dev" ]]; then
            /usr/bin/codesign --verify --deep --strict -R "$HERDR_MACOS_SIGNING_REQUIREMENT" "$source_app"
        fi

        local destination_app="${app_path}/Contents/Helpers/Herdr Core.app"
        rm -rf "$destination_app"
        mkdir -p "${app_path}/Contents/Helpers"
        # Preserve Herdr Core.app's own signature and sealed structure untouched.
        /usr/bin/ditto "$source_app" "$destination_app"

        herdr_copy_notices "$temp_dir" "${app_path}/Contents/Resources/herdr"
    )
}

bundle_herdr_linux() {
    local target_triple=$1
    local app_dir=$2

    (
        local temp_dir
        temp_dir=$(mktemp -d)
        trap 'rm -rf "$temp_dir"' EXIT

        herdr_fetch_and_extract "$target_triple" "$temp_dir"

        local source_binary="${temp_dir}/herdr-core"
        if [[ ! -f "$source_binary" ]]; then
            echo "Downloaded herdr-core archive is missing herdr-core" >&2
            exit 1
        fi

        local destination_dir="${app_dir}/libexec/herdr"
        rm -rf "$destination_dir"
        mkdir -p "$destination_dir"
        cp "$source_binary" "${destination_dir}/herdr-core"
        chmod 755 "${destination_dir}/herdr-core"

        herdr_copy_notices "$temp_dir" "$destination_dir"
    )
}
