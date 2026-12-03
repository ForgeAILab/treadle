#!/bin/bash
set -euo pipefail

usage() {
    echo 'Usage: bash ios/scripts/install-iphone.sh --device <identifier> --team <Personal-Team-ID>'
}
device_id=""
team_id=""
while [[ "$#" -gt 0 ]]; do
    case "$1" in
        --device|--team)
            [[ "$#" -ge 2 && -n "$2" && "$2" != --* ]] || { usage >&2; exit 2; }
            if [[ "$1" == --device ]]; then device_id="$2"; else team_id="$2"; fi
            shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done
[[ "$device_id" =~ ^[A-Za-z0-9-]+$ && "$team_id" =~ ^[A-Z0-9]{10}$ ]] || { usage >&2; exit 2; }
ios_root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$ios_root/.build"
run_dir=$(mktemp -d "$ios_root/.build/install.XXXXXX")
command -v python3 >/dev/null
xcodebuild -version
xcrun --find devicectl >/dev/null
xcrun devicectl device info details --device "$device_id" > "$run_dir/device.log"

build_args=(-project "$ios_root/Treadle.xcodeproj" -scheme Treadle -configuration Debug
    -destination 'generic/platform=iOS' -derivedDataPath "$ios_root/.build/DeviceDerivedData"
    -allowProvisioningUpdates -allowProvisioningDeviceRegistration
    CODE_SIGN_STYLE=Automatic "DEVELOPMENT_TEAM=$team_id")
xcodebuild "${build_args[@]}" build
xcodebuild "${build_args[@]}" -showBuildSettings -json > "$run_dir/build-settings.json"
app_path=$(python3 "$ios_root/scripts/build-product.py" "$run_dir/build-settings.json" app)
[[ -d "$app_path" && "$app_path" == *.app ]] || { echo "Built app not found: $app_path" >&2; exit 1; }
xcrun devicectl device install app --device "$device_id" "$app_path"
echo 'Installed. Personal Team profiles expire after seven days; rerun this command to rebuild and reinstall.'
