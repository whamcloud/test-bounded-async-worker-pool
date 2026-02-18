#!/bin/bash
# Install pre-commit hooks

HOOK_DIR=".git/hooks"
HOOK_FILE="$HOOK_DIR/pre-commit"
SCRIPT_FILE="scripts/pre-commit"

if [ ! -d "$HOOK_DIR" ]; then
    echo "Error: Not in a git repository"
    exit 1
fi

if [ ! -f "$SCRIPT_FILE" ]; then
    echo "Error: Pre-commit script not found at $SCRIPT_FILE"
    exit 1
fi

# Make the script executable
chmod +x "$SCRIPT_FILE"

# Create symlink
ln -sf "../../$SCRIPT_FILE" "$HOOK_FILE"

echo "✅ Pre-commit hooks installed successfully!"
echo "The hook will run automatically before each commit."
echo ""
echo "To bypass the hook (not recommended), use: git commit --no-verify"
