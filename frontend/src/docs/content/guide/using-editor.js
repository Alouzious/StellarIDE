export default {
  title: 'How to use the editor',
  description: 'Navigate files, save changes, and use the IDE toolbar.',
  editFile: 'guide/using-editor.js',
  sections: [
    {
      id: 'layout',
      title: 'IDE layout',
      body: `- **Left**: file explorer
- **Center**: code editor
- **Bottom**: terminal (compile, test, deploy, audit output)
- **Top**: Save, Compile, Test, Deploy, Audit, Explain, Fix, Share`,
    },
    {
      id: 'files',
      title: 'Working with files',
      body: `Click a file to open it. Changes auto-save after you pause typing, or click **Save** manually.

Create folders and files from the explorer menu. Renames sync to collaborators instantly.`,
    },
    {
      id: 'terminal',
      title: 'Terminal panel',
      body: `Choose the **Terminal** tab to open an interactive shell in your project. Run shell commands, Rust/Cargo commands, and Stellar CLI commands directly; type \`help\` for examples. Text files you create, edit, or delete in the terminal sync to the project and open IDE tabs, while generated folders and private config files are excluded.

Terminal sessions stay connected when you switch tabs or hide the panel. Use the **Output** tab for Compile, Test, Deploy, and Audit logs.`,
    },
    {
      id: 'ai-tools',
      title: 'Explain and Fix',
      body: `**Explain** opens a guide to your current contract.

**Fix with AI** proposes code changes when compile or audit errors appear. Review the diff before applying.`,
    },
  ],
}
