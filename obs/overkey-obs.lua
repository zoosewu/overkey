-- 切換 OBS 場景時，讓 overkey 換成對應的版面。
-- 要和 overkey.exe 放在同一個資料夾，版面清單才讀得到。

local obs = obslua
local ffi = require("ffi")
local user32 = ffi.load("user32")

ffi.cdef [[
typedef struct { uintptr_t kind; uint32_t size; const void *data; } overkey_copy_data;
void *FindWindowA(const char *class, const char *title);
intptr_t SendMessageTimeoutA(void *window, uint32_t message, uintptr_t wparam, intptr_t lparam,
                             uint32_t flags, uint32_t timeout, uintptr_t *result);
]]

local WM_COPYDATA = 0x004A
local SMTO_ABORTIFHUNG = 0x0002
local COPY_LAYOUT = 0x6F766B31 -- 與 src/main.rs 的同名常數一致

local BUILT_IN = { { "left", "左手區＋滑鼠" }, { "full", "全鍵盤" }, { "gamepad", "搖桿" } }

local settings

local function show(layout)
    local window = user32.FindWindowA("overkey", "overkey")
    if window == nil then
        return
    end
    local data = ffi.new("overkey_copy_data", COPY_LAYOUT, #layout, ffi.cast("const void *", layout))
    user32.SendMessageTimeoutA(window, WM_COPYDATA, 0, ffi.cast("intptr_t", ffi.cast("void *", data)),
        SMTO_ABORTIFHUNG, 200, nil)
end

local function apply()
    local scene = obs.obs_frontend_get_current_scene()
    if scene == nil then
        return
    end
    -- 以 UUID 記錄，場景改名後對應仍然有效。
    local layout = obs.obs_data_get_string(settings, obs.obs_source_get_uuid(scene))
    obs.obs_source_release(scene)
    if layout ~= "" then
        show(layout)
    end
end

local function on_event(event)
    if event == obs.OBS_FRONTEND_EVENT_SCENE_CHANGED or event == obs.OBS_FRONTEND_EVENT_FINISHED_LOADING then
        apply()
    end
end

local function layouts()
    local list, known = {}, {}
    for _, item in ipairs(BUILT_IN) do
        table.insert(list, item)
        known[item[1]] = true
    end
    local folder = obs.os_opendir(script_path() .. "layouts")
    if folder ~= nil then
        local entry = obs.os_readdir(folder)
        while entry ~= nil do
            local name = entry.d_name:match("^(.+)%.[tT][xX][tT]$")
            if name and not entry.directory and not known[name] then
                table.insert(list, { name, name })
            end
            entry = obs.os_readdir(folder)
        end
        obs.os_closedir(folder)
    end
    return list
end

function script_description()
    return "切換場景時，讓 overkey 換成對應的版面。"
end

function script_properties()
    local props = obs.obs_properties_create()
    local choices = layouts()
    local scenes = obs.obs_frontend_get_scenes()
    for _, scene in ipairs(scenes or {}) do
        local list = obs.obs_properties_add_list(props, obs.obs_source_get_uuid(scene), obs.obs_source_get_name(scene),
            obs.OBS_COMBO_TYPE_LIST, obs.OBS_COMBO_FORMAT_STRING)
        obs.obs_property_list_add_string(list, "不變", "")
        for _, item in ipairs(choices) do
            obs.obs_property_list_add_string(list, item[2], item[1])
        end
    end
    obs.source_list_release(scenes)
    return props
end

-- 改了對應就立即套用到目前場景。
function script_update(new_settings)
    settings = new_settings
    apply()
end

function script_load()
    obs.obs_frontend_add_event_callback(on_event)
end
