#!/usr/bin/env bash
# ==============================================================================
# Green'Up Link - Interactive Release & Version Bump Script
# ==============================================================================
# Usage: ./builds/release.sh
# ==============================================================================

set -euo pipefail

# Colors
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
CYAN='\033[0;36m'
WHITE='\033[1;37m'
GRAY='\033[0;90m'
NC='\033[0m'

# Move to repository root
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

write_header() {
    local title="$1"
    echo ""
    echo -e "${CYAN}==========================================================${NC}"
    echo -e "${CYAN}  ${title}${NC}"
    echo -e "${CYAN}==========================================================${NC}"
    echo ""
}

get_current_cargo_version() {
    local ver
    ver="$(sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n 1)"
    if [[ -z "$ver" ]]; then
        echo -e "${RED}❌ Error: Unable to read version from Cargo.toml${NC}" >&2
        exit 1
    fi
    printf '%s' "$ver"
}

set_project_version() {
    local new_version="$1"
    local cargo_toml="$REPO_ROOT/Cargo.toml"
    local cargo_lock="$REPO_ROOT/Cargo.lock"

    # 1. Update root Cargo.toml
    awk -v ver="$new_version" '
        /^version[[:space:]]*=[[:space:]]*"[^"]+"/ { sub(/"[^"]+"/, "\"" ver "\"") }
        { print }
    ' "$cargo_toml" > "${cargo_toml}.tmp" && mv "${cargo_toml}.tmp" "$cargo_toml"

    # 2. Update workspace packages in Cargo.lock
    if [[ -f "$cargo_lock" ]]; then
        awk -v ver="$new_version" '
            /^name[[:space:]]*=[[:space:]]*"greenup-(driver|link|protocol|simulator)"/ { in_pkg = 1; print; next }
            in_pkg && /^version[[:space:]]*=[[:space:]]*"[^"]+"/ { sub(/"[^"]+"/, "\"" ver "\""); in_pkg = 0; print; next }
            { in_pkg = 0; print }
        ' "$cargo_lock" > "${cargo_lock}.tmp" && mv "${cargo_lock}.tmp" "$cargo_lock"
    fi
}

write_header "Green'Up Link - GitHub Release Assistant"

# Check current branch and working tree status
CURRENT_BRANCH="$(git rev-parse --abbrev-ref HEAD)"
CURRENT_VERSION="$(get_current_cargo_version)"
DEFAULT_RELEASE_VERSION="${CURRENT_VERSION%%-dev*}"

echo -ne "Current branch : "
echo -e "${YELLOW}${CURRENT_BRANCH}${NC}"
echo -ne "Current version: "
echo -e "${YELLOW}${CURRENT_VERSION}${NC}"
echo ""

DIRTY_FILES="$(git status --porcelain)"
if [[ -n "$DIRTY_FILES" ]]; then
    echo -e "${YELLOW}⚠️  Warning: Working tree contains uncommitted changes:${NC}"
    git status --short
    echo ""
    read -r -p "Do you want to continue anyway? [y/N]: " CONTINUE_DIRTY
    if [[ ! "$CONTINUE_DIRTY" =~ ^[yY]$ ]]; then
        echo -e "${RED}Aborted. Please commit or stash your changes first.${NC}"
        exit 1
    fi
    echo ""
fi

# ------------------------------------------------------------------------------
# 1) Ask which version to release
# ------------------------------------------------------------------------------
read -r -p "1) Which version do you want to release? (Press Enter for '$DEFAULT_RELEASE_VERSION'): " INPUT_VERSION
if [[ -z "${INPUT_VERSION// /}" ]]; then
    RELEASE_VERSION="$DEFAULT_RELEASE_VERSION"
else
    # Trim whitespace and strip leading 'v'/'V' if provided
    RELEASE_VERSION="$(printf '%s' "$INPUT_VERSION" | sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//; s/^[vV]//')"
fi

if [[ ! "$RELEASE_VERSION" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    echo -e "${RED}❌ Error: Invalid version format '$RELEASE_VERSION'. Expected: X.Y.Z (e.g. 0.3.0)${NC}"
    exit 1
fi

MAJOR="${BASH_REMATCH[1]}"
MINOR="${BASH_REMATCH[2]}"

# ------------------------------------------------------------------------------
# 2) Confirm tag name
# ------------------------------------------------------------------------------
DEFAULT_TAG="v${RELEASE_VERSION}"
read -r -p "2) Confirm tag name '$DEFAULT_TAG'? ([Y/n] or enter a custom tag): " CONFIRM_TAG

if [[ -z "${CONFIRM_TAG// /}" || "$CONFIRM_TAG" =~ ^[yY]$ ]]; then
    TAG_NAME="$DEFAULT_TAG"
elif [[ "$CONFIRM_TAG" =~ ^[nN]$ ]]; then
    read -r -p "   Enter desired tag name (e.g. v$RELEASE_VERSION): " CUSTOM_TAG
    CUSTOM_TAG="$(printf '%s' "$CUSTOM_TAG" | sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//')"
    if [[ -z "$CUSTOM_TAG" ]]; then
        echo -e "${RED}❌ Aborted: No tag name provided.${NC}"
        exit 1
    fi
    TAG_NAME="$CUSTOM_TAG"
else
    TAG_NAME="$(printf '%s' "$CONFIRM_TAG" | sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//')"
fi

# Check if tag already exists locally
if [[ -n "$(git tag -l "$TAG_NAME")" ]]; then
    echo -e "${RED}❌ Error: Tag '$TAG_NAME' already exists locally!${NC}"
    echo -e "${YELLOW}   Delete it with 'git tag -d $TAG_NAME' if you want to recreate it.${NC}"
    exit 1
fi

# ------------------------------------------------------------------------------
# 3 & 4) Update project version to release version & create Git tag
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}3) Updating project version to '$RELEASE_VERSION'...${NC}"
set_project_version "$RELEASE_VERSION"

RELEASE_COMMIT_CREATED=false
if [[ -n "$(git status --porcelain Cargo.toml Cargo.lock)" ]]; then
    git add Cargo.toml Cargo.lock
    git commit -m "chore(release): prepare $TAG_NAME"
    RELEASE_COMMIT_CREATED=true
    echo -e "${GREEN}   -> Release commit created (version $RELEASE_VERSION).${NC}"
else
    echo -e "${GREEN}   -> Cargo.toml is already at version $RELEASE_VERSION (no commit needed).${NC}"
fi

echo -e "${CYAN}4) Creating Git tag '$TAG_NAME'...${NC}"
git tag -a "$TAG_NAME" -m "Release $TAG_NAME"
echo -e "${GREEN}   -> Tag '$TAG_NAME' created locally on $(git rev-parse --short HEAD).${NC}"

# Compute next development version (increment 2nd digit / minor + -dev)
NEXT_MINOR=$((MINOR + 1))
NEXT_DEV_VERSION="${MAJOR}.${NEXT_MINOR}.0-dev"

# ------------------------------------------------------------------------------
# 5) Ask confirmation to publish release on GitHub
# ------------------------------------------------------------------------------
echo ""
echo -e "${GRAY}----------------------------------------------------------${NC}"
echo -e "${WHITE}  Summary before publishing to GitHub:${NC}"
echo -e "${GREEN}  • Release version     : $RELEASE_VERSION${NC}"
echo -e "${GREEN}  • Git tag             : $TAG_NAME${NC}"
echo -e "${YELLOW}  • Branch              : $CURRENT_BRANCH${NC}"
echo -e "${CYAN}  • Next dev version    : $NEXT_DEV_VERSION${NC}"
echo -e "${GRAY}----------------------------------------------------------${NC}"
echo ""

read -r -p "5) Confirm GitHub release publication (push commit and tag '$TAG_NAME')? [y/N]: " CONFIRM_PUSH
if [[ ! "$CONFIRM_PUSH" =~ ^[yY]$ ]]; then
    echo ""
    echo -e "${YELLOW}⏪ Cancellation requested: cleaning up local tag...${NC}"
    git tag -d "$TAG_NAME" >/dev/null
    if [[ "$RELEASE_COMMIT_CREATED" == true ]]; then
        git reset --mixed HEAD~1 >/dev/null
        git checkout HEAD -- Cargo.toml Cargo.lock >/dev/null
        echo -e "${YELLOW}   -> Release commit reverted (back to $CURRENT_VERSION).${NC}"
    fi
    echo -e "${RED}Aborted cleanly. No changes were pushed to GitHub.${NC}"
    exit 0
fi

# ------------------------------------------------------------------------------
# 6) Push release version and tag to GitHub
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}6) Pushing branch '$CURRENT_BRANCH' and tag '$TAG_NAME' to GitHub...${NC}"
git push origin "$CURRENT_BRANCH"
git push origin "$TAG_NAME"
echo -e "${GREEN}   -> Tag '$TAG_NAME' pushed! GitHub Actions workflow has been triggered.${NC}"

# ------------------------------------------------------------------------------
# 7) Increment minor version (2nd digit) with -dev suffix and commit
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}7) Bumping project to next development version: '$NEXT_DEV_VERSION'...${NC}"
set_project_version "$NEXT_DEV_VERSION"

git add Cargo.toml Cargo.lock
git commit -m "chore: bump version to $NEXT_DEV_VERSION"
echo -e "${GREEN}   -> Commit created for '$NEXT_DEV_VERSION'.${NC}"

# ------------------------------------------------------------------------------
# 8) Push new -dev version to GitHub
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}8) Pushing new version '$NEXT_DEV_VERSION' to GitHub...${NC}"
git push origin "$CURRENT_BRANCH"

write_header "🎉 Operation completed successfully!"
echo -e "${GREEN}  • Published release : $TAG_NAME (v$RELEASE_VERSION)${NC}"
echo -e "${CYAN}  • Branch $CURRENT_BRANCH       : $NEXT_DEV_VERSION${NC}"
echo -e "${YELLOW}  • CI build tracking : https://github.com/BolzaW/greenup-link/actions${NC}"
echo ""
