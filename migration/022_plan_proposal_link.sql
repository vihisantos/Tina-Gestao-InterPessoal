-- Vincula propostas do chat ao plano que as originou.
-- Migration aditiva e forward-only: nenhuma migration publicada é alterada.
-- `plan_id` nulo identifica propostas legadas/independentes, que não são
-- canceladas quando um plano é cancelado.

ALTER TABLE chat_department_proposals ADD COLUMN plan_id TEXT REFERENCES chat_tool_plans(id) ON DELETE RESTRICT;
ALTER TABLE chat_organization_proposals ADD COLUMN plan_id TEXT REFERENCES chat_tool_plans(id) ON DELETE RESTRICT;
ALTER TABLE chat_position_proposals ADD COLUMN plan_id TEXT REFERENCES chat_tool_plans(id) ON DELETE RESTRICT;
ALTER TABLE chat_tool_access_proposals ADD COLUMN plan_id TEXT REFERENCES chat_tool_plans(id) ON DELETE RESTRICT;
ALTER TABLE chat_contract_drafts ADD COLUMN plan_id TEXT REFERENCES chat_tool_plans(id) ON DELETE RESTRICT;

CREATE INDEX IF NOT EXISTS idx_chat_department_proposals_plan ON chat_department_proposals(installation_id, plan_id);
CREATE INDEX IF NOT EXISTS idx_chat_organization_proposals_plan ON chat_organization_proposals(installation_id, plan_id);
CREATE INDEX IF NOT EXISTS idx_chat_position_proposals_plan ON chat_position_proposals(installation_id, plan_id);
CREATE INDEX IF NOT EXISTS idx_chat_tool_access_proposals_plan ON chat_tool_access_proposals(installation_id, plan_id);
CREATE INDEX IF NOT EXISTS idx_chat_contract_drafts_plan ON chat_contract_drafts(installation_id, plan_id);
