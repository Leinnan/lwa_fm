-- Folder Usage: a table of the folders under the current one, or of the Rust
-- projects anywhere below it, with their real disk use and last change.
--
-- Sizes come from fs.usage, which counts hardlinks once: adding up file sizes
-- reads about twice the truth on a Cargo target folder. "Last change" is the
-- newest file outside build output, since building touches target and a
-- folder's own date misses edits further down.

local row_actions = require("lib.rows")

local M = { actions = {} }

local function cells(row)
  local usage = row.usage
  return {
    size = usage and usage.bytes,
    modified = usage and usage.newest,
    target = row.cargo_target and usage.parts.target or nil,
  }
end

local function tooltip(row)
  if row.error then
    return row.error
  end
  if row.usage.errors > 0 then
    return row.usage.errors .. " items could not be read. The measured size may be incomplete."
  end
end

---@param ctx Context
---@param values table
local function run(ctx, values)
  local mode = values.show == "rust" and "rust" or "subfolders"
  local subtitle = (mode == "rust" and "Projects" or "Folders") .. ": {count} · {total}"
  if dirfleet.os == "windows" then
    subtitle = subtitle .. " (file sizes)"
  end
  local finding = mode == "rust" and "Looking for Rust projects…" or "Finding subfolders…"
  dirfleet.app.show_table({
    title = "Folder Usage: " .. dirfleet.path.name(ctx.dir),
    subtitle = subtitle,
    progress = finding,
    refresh_action = "refresh_row",
    columns = {
      { id = "name", label = "Folder" },
      { id = "size", label = "Size", kind = "size" },
      { id = "target", label = "target", kind = "size" },
      { id = "modified", label = "Last change", kind = "time" },
    },
    sort = { column = "size", descending = true },
  })
  local finished, err = dirfleet.fs.scan_folder_usage({
    mode = mode,
    on_batch = function(batch)
      local rows = {}
      for i, row in ipairs(batch.rows) do
        local values = cells(row)
        values.name = row.name
        rows[i] = { path = row.path, cells = values, tooltip = tooltip(row), menu = row_actions.menu(row.path, row.cargo) }
      end
      local caption = subtitle
      if batch.unreadable > 0 then
        caption = caption .. ". " .. batch.unreadable
          .. (batch.unreadable == 1 and " item" or " items") .. " could not be read"
      end
      if batch.omitted > 0 then
        caption = caption .. ". " .. batch.omitted
          .. (batch.omitted == 1 and " folder name" or " folder names") .. " could not be displayed"
      end
      local progress
      if batch.discovering then
        progress = finding .. " " .. batch.measured .. " measured"
      else
        progress = "Scanning " .. batch.measured .. " of " .. batch.discovered
        if batch.discovered > 0 then
          dirfleet.job.progress(batch.measured / batch.discovered)
        end
      end
      dirfleet.app.update_table_rows({
        rows = rows,
        subtitle = caption,
        progress = progress,
        complete = batch.complete,
      })
    end,
  })
  if not finished then
    return err == "cancelled" and { skipped = true } or { error = err }
  end
end

M.actions.scan = { run = run }

--- One folder measured again, after something changed it.
M.actions.refresh_row = {
  run = function()
    local row_error
    local finished, err = dirfleet.fs.scan_folder_usage({
      mode = "folder",
      on_batch = function(batch)
        for _, row in ipairs(batch.rows) do
          if row.missing then
            dirfleet.app.update_table_row({ path = row.path, remove = true })
          elseif row.usage then
            local values = cells(row)
            local clear = {}
            if not values.modified then
              clear[#clear + 1] = "modified"
            end
            if not values.target then
              clear[#clear + 1] = "target"
            end
            dirfleet.app.update_table_row({
              path = row.path,
              cells = values,
              clear = clear,
              tooltip = tooltip(row) or "",
            })
          else
            row_error = row.error
          end
        end
      end,
    })
    if not finished then
      return err == "cancelled" and { skipped = true } or { error = err }
    end
    if row_error then
      return { error = row_error }
    end
  end,
}

--- The whole folder, sources included, so the Trash is the default and the
--- dialog says exactly what goes.
M.actions.remove_folder = {
  form = function(ctx)
    local path = ctx.dir
    local title = "Remove " .. dirfleet.path.name(path) .. "?"
    local refusal = row_actions.removal_refusal(path)
    if refusal then
      return { title = title, blocked = true, fields = { { type = "info", text = refusal } } }
    end
    local usage = dirfleet.fs.usage(path)
    local size = usage and dirfleet.fmt.size(usage.freed) or "unknown size"
    local fields = {
      { type = "info", text = "This whole folder and everything in it:" },
      { type = "paths", rows = { { path = path, size = size } } },
    }
    if usage and usage.errors > 0 then
      fields[#fields + 1] = { type = "info", text = usage.errors .. " items in it could not be read, so it may be larger." }
    end
    if dirfleet.fs.exists(dirfleet.path.join(path, ".git")) then
      fields[#fields + 1] = { type = "info", text = "It has a git repository: unpushed commits and uncommitted changes go with it." }
    end
    fields[#fields + 1] = {
      id = "how",
      type = "radio",
      label = "How",
      options = { { "trash", "Move to Trash" }, { "delete", "Delete permanently" } },
      default = "trash",
      help = "The Trash can restore it, but the disk space comes back only when it is emptied.",
    }
    return {
      title = title,
      submit = "Move to Trash",
      submit_when = {
        { when = { field = "how", equals = "delete" }, label = "Delete " .. size, danger = true },
      },
      fields = fields,
    }
  end,

  validate = function(ctx)
    return row_actions.removal_refusal(ctx.dir)
  end,

  run = function(ctx, values)
    local refusal = row_actions.removal_refusal(ctx.dir)
    if refusal then
      return { error = refusal }
    end
    if values.how == "delete" then
      dirfleet.ops.delete(ctx.dir)
    else
      dirfleet.ops.trash(ctx.dir)
    end
  end,
}

return M
