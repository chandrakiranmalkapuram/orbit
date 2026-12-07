export type FileKind =
  | 'image'
  | 'archive'
  | 'pdf'
  | 'document'
  | 'spreadsheet'
  | 'presentation'
  | 'audio'
  | 'video'
  | 'unknown';

export type ActionCategory =
  | 'format'
  | 'transform'
  | 'optimize'
  | 'archive'
  | 'organize'
  | 'edit'
  | 'security'
  | 'utility';

export interface ChoiceOption {
  value: string;
  label: string;
}

export type ActionParameterType =
  | { type: 'quality'; min: number; max: number; default: number }
  | { type: 'scale'; presets: number[]; default: number }
  | { type: 'dimensions'; defaultWidth: number; defaultHeight: number }
  | { type: 'backgroundColor'; default: string }
  | { type: 'text'; label: string; placeholder: string; default: string; secret: boolean }
  | { type: 'choice'; label: string; options: ChoiceOption[]; default: string };

export interface ActionDefinition {
  id: string;
  label: string;
  detail: string;
  symbol: string;
  category: ActionCategory;
  engine: string;
  inputFormats: string[];
  outputFormat?: string;
  available: boolean;
  limitations?: string;
  supportsBatch: boolean;
  supportsProgress: boolean;
  outputNamingRule: string;
  parameter?: ActionParameterType;
  isPrimary: boolean;
}

export interface FileMetadata {
  path: string;
  name: string;
  extension: string;
  kind: FileKind;
  mime: string;
  size: number;
  width?: number;
  height?: number;
  formatName?: string;
  hasAlpha?: boolean;
  actions: ActionDefinition[];
}

export interface SelectionMetadata {
  files: FileMetadata[];
  isMulti: boolean;
  totalSize: number;
  summaryLabel: string;
  actions: ActionDefinition[];
}

export interface ActionExecutionRequest {
  path?: string;
  paths?: string[];
  actionId: string;
  quality?: number;
  scalePercent?: number;
  targetWidth?: number;
  targetHeight?: number;
  bgColor?: string;
  textValue?: string;
  choiceValue?: string;
}

export interface OperationResult {
  outputPaths: string[];
  message: string;
  details?: string;
}
