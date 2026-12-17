-- Add the project environment kind to the management profiles (chg-dd1shm).
ALTER TABLE p10_management_profiles DROP CONSTRAINT p10_management_profiles_kind_check;
ALTER TABLE p10_management_profiles
    ADD CONSTRAINT p10_management_profiles_kind_check CHECK (kind IN ('placement_profile', 'call_policy', 'environment_profile', 'project_environment'));
ALTER TABLE p10_profile_bindings DROP CONSTRAINT p10_profile_bindings_profile_kind_check;
ALTER TABLE p10_profile_bindings
    ADD CONSTRAINT p10_profile_bindings_profile_kind_check CHECK (profile_kind IN ('placement_profile', 'call_policy', 'environment_profile', 'project_environment'));
