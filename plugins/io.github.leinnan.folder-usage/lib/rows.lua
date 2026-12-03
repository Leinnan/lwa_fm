-- Actions offered on each Folder Usage row.

local M = {}

--- A row's menu entries. The Cargo ones are Rust Clean's actions, which ask
--- Cargo where the output really is, so a workspace member's row clears the
--- workspace's folder, and they show what would go before anything does.
function M.menu(path, cargo)
  local name = dirfleet.path.name(path)
  local items = {}
  if cargo then
    items[#items + 1] = {
      label = "Clear incremental…",
      action = "io.github.leinnan.rust-clean.clear_incremental",
      danger = true,
      busy = "Clearing incremental…",
      title = "Clear incremental for " .. name .. "?",
    }
    items[#items + 1] = {
      label = "Clear target…",
      action = "io.github.leinnan.rust-clean.clear_target",
      danger = true,
      busy = "Clearing target…",
      title = "Clear target for " .. name .. "?",
    }
  end
  items[#items + 1] = {
    label = "Remove folder…",
    action = "io.github.leinnan.folder-usage.remove_folder",
    danger = true,
    busy = "Removing…",
    title = "Remove " .. name .. "?",
  }
  return items
end

--- Why `path` must not be removed: the root of a disk, or a folder holding
--- the user's home.
function M.removal_refusal(path)
  if not dirfleet.path.parent(path) then
    return path .. " is the root of a disk, so it stays."
  end
  local home = dirfleet.path.home()
  local base = path:gsub("[/\\]+$", "")
  if home then
    local after = home:sub(#base + 1, #base + 1)
    if home == base or (home:sub(1, #base) == base and (after == "/" or after == "\\")) then
      return path .. " holds your home folder, so it stays."
    end
  end
end

return M
