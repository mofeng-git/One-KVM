# Shared Cargo feature selection for Linux DEB and OpenWrt APK builds.
select_linux_features() {
    feature_args=()
    if [[ "${ONE_KVM_FEATURES+x}" ]]; then
        feature_args+=(--no-default-features)
        if [[ -n "$ONE_KVM_FEATURES" ]]; then
            feature_args+=(--features "$ONE_KVM_FEATURES")
        fi
    fi
    case "$1" in
        aarch64-*|armv7-*) feature_args+=(--features rkmpp) ;;
    esac
}
