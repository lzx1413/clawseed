package dev.clawseed.demo.datatransfer

import androidx.annotation.StringRes
import dev.clawseed.demo.R

/** Categories of data that can be exported/imported. */
enum class DataCategory(
    @param:StringRes val labelRes: Int,
    @param:StringRes val descriptionRes: Int,
) {
    CONFIG(
        labelRes = R.string.enum_data_category_config,
        descriptionRes = R.string.enum_data_category_config_desc,
    ),
    MEMORY(
        labelRes = R.string.enum_data_category_memory,
        descriptionRes = R.string.enum_data_category_memory_desc,
    ),
    SESSIONS(
        labelRes = R.string.enum_data_category_sessions,
        descriptionRes = R.string.enum_data_category_sessions_desc,
    ),
    SKILLS(
        labelRes = R.string.enum_data_category_skills,
        descriptionRes = R.string.enum_data_category_skills_desc,
    ),
    PLUGINS(R.string.enum_data_category_plugins, R.string.enum_data_category_plugins_desc),
    USER_PROFILE(
        labelRes = R.string.enum_data_category_user_profile,
        descriptionRes = R.string.enum_data_category_user_profile_desc,
    ),
    PERSONALITY(
        labelRes = R.string.enum_data_category_personality,
        descriptionRes = R.string.enum_data_category_personality_desc,
    ),
    WORKSPACES(
        labelRes = R.string.enum_data_category_workspaces,
        descriptionRes = R.string.enum_data_category_workspaces_desc,
    ),
}
