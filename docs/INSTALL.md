# Install

You build the plugin file yourself. GitHub does the work in your copy of this repository, so you install nothing to build it. You need a free GitHub account.

## 1. Build the file

1. Sign in to GitHub and [fork this repository](https://github.com/2geeky/phoenix-quest-completer/fork). Select **Create fork**.
2. In your fork, open the **Actions** tab. Select **I understand my workflows, go ahead and enable them**.
3. In the list on the left, select **build**.
4. Select **Run workflow**, then the green **Run workflow** button.
5. Wait a few minutes until the run shows a green check mark. Open it.
6. Under **Artifacts**, select **phoenix-quests.wasm** to download it.

## 2. Add it to Sunbird

You need [Sunbird](https://github.com/sunbird-tools/sunbird) in your Discord desktop app. Follow the instructions in its repository.

1. In Discord, open the Sunbird **Plugins** page.
2. Select **+ File** and choose `phoenix-quests.wasm`.
3. Review the requested grants and the [settings](USAGE.md#settings).
4. Type `/phoenix preview`. A panel appears for 15 seconds.
5. Type `/phoenix start`.

**View only** is on, so a first run only reads your quest list. See [first run](USAGE.md#first-run) before you turn it off.

## Update

1. In your fork, select **Sync fork**, then **Update branch**.
2. Build again with steps 3 to 6.
3. Add the new file in Sunbird.

An update from a version without **View only** turns it on. Quests do not progress until you turn it off. With **Notify** on, view only reads your quest list each time Discord starts.

## If something fails

| What you see | What to do |
| --- | --- |
| No **build** entry under Actions | Sync your fork, then reload the page. |
| The run has a red cross | Open the run and read the failed step. [Report it](https://github.com/2geeky/phoenix-quest-completer/issues) with that text. |
| Sunbird says the plugin was built for another Sunbird | Update Sunbird, then sync your fork and build again. |

To build on your own computer instead, use the [build guide](BUILDING.md).
