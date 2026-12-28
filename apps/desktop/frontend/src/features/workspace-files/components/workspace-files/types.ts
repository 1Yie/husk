import { type WorkspaceFileRequest } from '../../lib/file-reference';

export interface WorkspaceFilesProps {
	root: string;
	onOpenWorkspace?: () => void;
	onBack?: () => void;
	openRequest?: WorkspaceFileRequest;
}
