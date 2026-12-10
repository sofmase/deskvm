// Minimal Plasma does not include Discover. Adjust only the default task manager pins.
if (!applicationExists("org.kde.discover.desktop")) {
    for (const panel of panels()) {
        for (const widget of panel.widgets()) {
            if (widget.type !== "org.kde.plasma.icontasks" && widget.type !== "org.kde.plasma.taskmanager") {
                continue;
            }
            widget.currentConfigGroup = ["General"];
            if (widget.configKeys.indexOf("launchers") === -1) {
                widget.writeConfig("launchers", [
                    "applications:systemsettings.desktop",
                    "preferred://filemanager",
                    "preferred://browser",
                ]);
            }
        }
    }
}
