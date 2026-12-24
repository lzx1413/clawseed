package dev.clawseed.demo.datatransfer

import androidx.annotation.StringRes
import dev.clawseed.demo.R

/** Categories of data that can be exported/imported. */
enum class DataCategory(
    @param:StringRes val labelRes: Int,
) {
    CONFIG(R.string.enum_data_category_config),
    MEMORY(R.string.enum_data_category_memory),
    SESSIONS(R.string.enum_data_category_sessions),
    SKILLS(R.string.enum_data_category_skills),
    PLUGINS(R.string.enum_data_category_plugins),
    USER_PROFILE(R.string.enum_data_category_user_profile),
    PERSONALITY(R.string.enum_data_category_personality),
    WORKSPACES(R.string.enum_data_category_workspaces),
}
